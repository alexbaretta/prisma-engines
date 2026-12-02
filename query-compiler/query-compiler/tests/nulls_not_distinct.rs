//! Prisma Lossless fork (H-8): findUnique on a `@@unique(nullsNotDistinct: true)` with a null member.

use quaint::{
    prelude::{ConnectionInfo, ExternalConnectionInfo, SqlFamily},
    visitor::Postgres,
};
use query_core::{QueryDocument, QueryGraphBuilder, schema::QuerySchema};
use query_structure::psl;
use request_handlers::{JsonBatchQuery, JsonBody, JsonSingleQuery, RequestBody};
use serde_json::{Value, json};
use sql_query_builder::{Context, SqlQueryBuilder};
use std::sync::Arc;

const NULLS_NOT_DISTINCT: &str = r#"
datasource db {
  provider = "postgresql"
}

model A {
  id Int     @id
  a  Int
  b  String?
  c  String?

  @@unique([a, b], nullsNotDistinct: true)
  @@unique([c], nullsNotDistinct: true)
}
"#;

const PLAIN: &str = r#"
datasource db {
  provider = "postgresql"
}

model A {
  id Int     @id
  a  Int
  b  String?
  c  String? @unique

  @@unique([a, b])
}
"#;

fn query_schema(schema: &str) -> Arc<QuerySchema> {
    let schema = psl::validate_without_extensions(schema.to_owned().into());
    assert!(!schema.diagnostics.has_errors(), "{:?}", schema.diagnostics);
    Arc::new(query_core::schema::build(Arc::new(schema), true))
}

fn find_unique(r#where: Value) -> Value {
    json!({
        "modelName": "A",
        "action": "findUnique",
        "query": { "arguments": { "where": r#where }, "selection": { "$scalars": true } }
    })
}

fn compile(schema: &str, r#where: Value) -> Result<String, String> {
    compile_query(schema, find_unique(r#where))
}

fn compile_query(schema: &str, query: Value) -> Result<String, String> {
    let query_schema = query_schema(schema);
    let query: JsonSingleQuery = serde_json::from_value(query).unwrap();
    let doc = RequestBody::Json(JsonBody::Single(query))
        .into_doc(&query_schema)
        .map_err(|err| err.to_string())?;
    let QueryDocument::Single(query) = doc else {
        panic!("expected a single query");
    };
    let graph = QueryGraphBuilder::new(&query_schema)
        .build(query)
        .map_err(|err| err.to_string())?;
    let connection_info = ConnectionInfo::External(ExternalConnectionInfo::new(SqlFamily::Postgres, None, None, true));
    let ctx = Context::new(&connection_info, None);
    let expr =
        query_compiler::translate(graph, &SqlQueryBuilder::<Postgres<'_>>::new(ctx)).map_err(|err| err.to_string())?;
    Ok(expr
        .pretty_print(false, 400)
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" "))
}

fn compacts(schema: &str, wheres: Vec<Value>) -> bool {
    let query_schema = query_schema(schema);
    let batch: JsonBatchQuery =
        serde_json::from_value(json!({ "batch": wheres.into_iter().map(find_unique).collect::<Vec<_>>() })).unwrap();
    let doc = RequestBody::Json(JsonBody::Batch(batch))
        .into_doc(&query_schema)
        .unwrap();
    let QueryDocument::Multi(batch) = doc else {
        panic!("expected a batch");
    };
    batch.compact(&query_schema).is_compact()
}

#[test]
fn a_null_compound_member_is_matched_with_is_null() {
    let sql = compile(NULLS_NOT_DISTINCT, json!({ "a_b": { "a": 1, "b": null } })).unwrap();
    assert!(sql.contains(r#""A"."a" = $1 AND "A"."b" IS NULL"#), "{sql}");

    // Non-null members are unchanged.
    let sql = compile(NULLS_NOT_DISTINCT, json!({ "a_b": { "a": 1, "b": "x" } })).unwrap();
    assert!(sql.contains(r#""A"."b" = $2"#), "{sql}");
}

#[test]
fn a_single_field_nulls_not_distinct_unique_accepts_null() {
    let sql = compile(NULLS_NOT_DISTINCT, json!({ "c": null })).unwrap();
    assert!(sql.contains(r#""A"."c" IS NULL"#), "{sql}");
}

#[test]
fn a_plain_unique_refuses_null() {
    let err = compile(PLAIN, json!({ "a_b": { "a": 1, "b": null } })).unwrap_err();
    assert!(err.contains("b"), "{err}");
    let err = compile(PLAIN, json!({ "c": null })).unwrap_err();
    assert!(err.contains("c"), "{err}");
}

#[test]
fn null_members_are_not_compacted_into_a_find_many() {
    // Control: non-null lookups still compact.
    assert!(compacts(
        NULLS_NOT_DISTINCT,
        vec![
            json!({ "a_b": { "a": 1, "b": "x" } }),
            json!({ "a_b": { "a": 2, "b": "y" } })
        ]
    ));
    assert!(!compacts(
        NULLS_NOT_DISTINCT,
        vec![
            json!({ "a_b": { "a": 1, "b": "x" } }),
            json!({ "a_b": { "a": 2, "b": null } })
        ]
    ));
    assert!(!compacts(
        NULLS_NOT_DISTINCT,
        vec![json!({ "c": "x" }), json!({ "c": null })]
    ));
}

#[test]
fn a_cursor_with_a_null_member_locates_its_row() {
    let page = |cursor: Value| {
        compile_query(
            NULLS_NOT_DISTINCT,
            json!({
                "modelName": "A",
                "action": "findMany",
                "query": {
                    "arguments": { "cursor": cursor, "orderBy": [{ "id": "asc" }], "take": 2 },
                    "selection": { "$scalars": true }
                }
            }),
        )
    };
    let sql = page(json!({ "a_b": { "a": 1, "b": null } })).unwrap();
    assert!(
        sql.contains(r#"(SELECT "A"."id" FROM "A" WHERE ("A"."a" = $1 AND "A"."b" IS NULL))"#),
        "{sql}"
    );
    let sql = page(json!({ "c": null })).unwrap();
    assert!(
        sql.contains(r#"(SELECT "A"."id" FROM "A" WHERE ("A"."c" IS NULL))"#),
        "{sql}"
    );

    // Without a null member the row comparison is unchanged.
    let sql = page(json!({ "a_b": { "a": 1, "b": "x" } })).unwrap();
    assert!(sql.contains(r#"WHERE ("A"."a","A"."b") = ($1,$2))"#), "{sql}");
}
