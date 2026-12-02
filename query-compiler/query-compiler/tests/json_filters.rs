//! Prisma Lossless fork (H-2): PostgreSQL Json object containment (`object_contains`) and key
//! existence (`has_key`, `has_no_key`).

use quaint::{
    prelude::{ConnectionInfo, ExternalConnectionInfo, SqlFamily},
    visitor::{Postgres, Sqlite},
};
use query_core::{QueryDocument, QueryGraphBuilder};
use query_structure::psl;
use request_handlers::{JsonBody, JsonSingleQuery, RequestBody};
use serde_json::{Value, json};
use sql_query_builder::{Context, SqlQueryBuilder};
use std::sync::Arc;

fn compile(provider: &str, filter: Value) -> Result<String, String> {
    let schema =
        format!("datasource db {{\n  provider = \"{provider}\"\n}}\nmodel Doc {{\n  id   Int  @id\n  meta Json\n}}\n");
    let schema = psl::validate_without_extensions(schema.into());
    assert!(!schema.diagnostics.has_errors(), "{:?}", schema.diagnostics);
    let query_schema = Arc::new(query_core::schema::build(Arc::new(schema), true));

    let query: JsonSingleQuery = serde_json::from_value(json!({
        "modelName": "Doc",
        "action": "findMany",
        "query": { "arguments": { "where": filter }, "selection": { "$scalars": true } }
    }))
    .unwrap();
    let doc = RequestBody::Json(JsonBody::Single(query))
        .into_doc(&query_schema)
        .map_err(|err| err.to_string())?;
    let QueryDocument::Single(query) = doc else {
        panic!("expected a single query");
    };
    let graph = QueryGraphBuilder::new(&query_schema)
        .build(query)
        .map_err(|err| err.to_string())?;

    let family = if provider == "sqlite" {
        SqlFamily::Sqlite
    } else {
        SqlFamily::Postgres
    };
    let connection_info = ConnectionInfo::External(ExternalConnectionInfo::new(family, None, None, true));
    let ctx = Context::new(&connection_info, None);
    let expr = match family {
        SqlFamily::Sqlite => query_compiler::translate(graph, &SqlQueryBuilder::<Sqlite<'_>>::new(ctx)),
        _ => query_compiler::translate(graph, &SqlQueryBuilder::<Postgres<'_>>::new(ctx)),
    }
    .map_err(|err| err.to_string())?;
    Ok(expr
        .pretty_print(false, 400)
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" "))
}

fn json(value: Value) -> Value {
    json!({ "$type": "Json", "value": value.to_string() })
}

#[test]
fn object_contains_is_jsonb_containment_on_objects() {
    let sql = compile(
        "postgresql",
        json!({ "meta": { "object_contains": json(json!({ "a": 1 })) } }),
    )
    .unwrap();
    assert!(sql.contains(r#""Doc"."meta" @> $1"#), "{sql}");
    assert!(sql.contains(r#"JSONB_TYPEOF("Doc"."meta") = $2"#), "{sql}");
    assert!(sql.contains(r#"const(String("object"))"#), "{sql}");

    let sql = compile(
        "postgresql",
        json!({ "meta": { "path": ["grant"], "object_contains": json(json!({ "a": 1 })) } }),
    )
    .unwrap();
    assert!(
        sql.contains(r##"("Doc"."meta"#>ARRAY[$1]::text[])::jsonb @> $2"##),
        "{sql}"
    );
}

#[test]
fn has_key_and_has_no_key_test_object_keys() {
    let sql = compile("postgresql", json!({ "meta": { "has_key": "k" } })).unwrap();
    assert!(
        sql.contains(r#"("Doc"."meta" ? $1 AND JSONB_TYPEOF("Doc"."meta") = $2)"#),
        "{sql}"
    );
    assert!(sql.contains(r#"const(String("k"))"#), "{sql}");

    // has_no_key: an object without the key (the positive form OR "not an object", negated).
    let sql = compile("postgresql", json!({ "meta": { "has_no_key": "k" } })).unwrap();
    assert!(
        sql.contains(r#"("Doc"."meta" ? $1 OR JSONB_TYPEOF("Doc"."meta") != $2)"#) && sql.contains("NOT"),
        "{sql}"
    );

    // NOT has_key is has_no_key.
    let not_has = compile("postgresql", json!({ "NOT": { "meta": { "has_key": "k" } } })).unwrap();
    assert!(not_has.contains(r#""Doc"."meta" ? $1"#), "{not_has}");
}

#[test]
fn the_filters_are_postgresql_only() {
    let err = compile("sqlite", json!({ "meta": { "has_key": "k" } })).unwrap_err();
    assert!(err.contains("has_key"), "{err}");
}

#[test]
fn array_element_contains_matches_element_text() {
    let sql = compile("postgresql", json!({ "meta": { "array_element_contains": "ab" } })).unwrap();
    assert!(
        sql.contains(r#"(EXISTS (SELECT 1 FROM jsonb_array_elements_text(CASE WHEN JSONB_TYPEOF("Doc"."meta") = 'array' THEN "Doc"."meta" END) AS "__prisma_e"("v") WHERE "__prisma_e"."v" LIKE $1) AND JSONB_TYPEOF("Doc"."meta") = $2)"#),
        "{sql}"
    );
    assert!(sql.contains(r#"const(String("%ab%"))"#), "{sql}");
    assert!(sql.contains(r#"const(String("array"))"#), "{sql}");

    let sql = compile(
        "postgresql",
        json!({ "meta": { "path": ["tags"], "array_element_contains": "AB", "mode": "insensitive" } }),
    )
    .unwrap();
    assert!(
        sql.contains(r##"jsonb_array_elements_text(CASE WHEN JSONB_TYPEOF(("Doc"."meta"#>ARRAY[$1]::text[])::jsonb) = 'array' THEN ("Doc"."meta"#>ARRAY[$2]::text[])::jsonb END)"##),
        "{sql}"
    );
    assert!(sql.contains("ILIKE"), "{sql}");

    let sql = compile(
        "postgresql",
        json!({ "NOT": { "meta": { "array_element_contains": "ab" } } }),
    )
    .unwrap();
    assert!(sql.contains("NOT"), "{sql}");
    assert!(sql.contains(r#"JSONB_TYPEOF("Doc"."meta") != $2"#), "{sql}");
}
