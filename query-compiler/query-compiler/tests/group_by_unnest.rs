//! Prisma Lossless fork (H-7): `groupBy` over the elements of a JSON array (`unnest`).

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

fn compile(provider: &str, arguments: Value) -> Result<String, String> {
    let model = "model Doc {\n  id   Int    @id\n  tags Json?\n  meta Json?\n  kind String\n}\n";
    let schema = format!("datasource db {{\n  provider = \"{provider}\"\n}}\n{model}");
    let schema = psl::validate_without_extensions(schema.into());
    assert!(!schema.diagnostics.has_errors(), "{:?}", schema.diagnostics);
    let query_schema = Arc::new(query_core::schema::build(Arc::new(schema), true));

    let mut selection = serde_json::Map::new();
    for field in arguments["by"].as_array().unwrap() {
        selection.insert(field.as_str().unwrap().to_owned(), json!(true));
    }
    selection.insert("_count".to_owned(), json!({ "selection": { "_all": true } }));
    let query: JsonSingleQuery = serde_json::from_value(json!({
        "modelName": "Doc",
        "action": "groupBy",
        "query": {
            "arguments": arguments,
            "selection": selection
        }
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

#[test]
fn groups_by_each_element_through_a_lateral_join() {
    let sql = compile(
        "postgresql",
        json!({ "by": ["tags"], "unnest": { "tags": true }, "orderBy": [{ "tags": "asc" }] }),
    )
    .unwrap();
    assert!(
        sql.contains(r#"INNER JOIN LATERAL (SELECT jsonb_array_elements(CASE WHEN JSONB_TYPEOF("Doc"."tags") = 'array' THEN "Doc"."tags" END) AS "element") AS "__prisma_unnest" ON 1=1"#),
        "{sql}"
    );
    assert!(sql.contains(r#""__prisma_unnest"."element" AS "tags""#), "{sql}");
    assert!(sql.contains(r#"GROUP BY "__prisma_unnest"."element""#), "{sql}");
    assert!(sql.contains(r#"ORDER BY "__prisma_unnest"."element" ASC"#), "{sql}");
}

#[test]
fn other_by_fields_and_filters_are_unchanged() {
    let sql = compile(
        "postgresql",
        json!({ "by": ["tags", "kind"], "unnest": { "tags": true }, "where": { "kind": "a" } }),
    )
    .unwrap();
    assert!(
        sql.contains(r#"GROUP BY "__prisma_unnest"."element", "Doc"."kind""#),
        "{sql}"
    );
    assert!(sql.contains(r#"WHERE "Doc"."kind" = $1"#), "{sql}");

    // `unnest: { tags: false }` is no unnest.
    let sql = compile("postgresql", json!({ "by": ["tags"], "unnest": { "tags": false } })).unwrap();
    assert!(!sql.contains("LATERAL"), "{sql}");
}

#[test]
fn refusals() {
    let err = compile("postgresql", json!({ "by": ["kind"], "unnest": { "tags": true } })).unwrap_err();
    assert!(
        err.contains("`unnest` names `tags`, which is not in the by-arguments"),
        "{err}"
    );

    let err = compile(
        "postgresql",
        json!({ "by": ["tags", "meta"], "unnest": { "tags": true, "meta": true } }),
    )
    .unwrap_err();
    assert!(err.contains("`unnest` takes at most one field"), "{err}");

    let err = compile(
        "postgresql",
        json!({ "by": ["tags"], "unnest": { "tags": true }, "having": { "tags": { "not": { "$type": "Json", "value": "null" } } } }),
    )
    .unwrap_err();
    assert!(
        err.contains("`having` cannot filter `tags`, which is unnested"),
        "{err}"
    );

    // Only Json fields are offered, and only on PostgreSQL.
    assert!(compile("postgresql", json!({ "by": ["kind"], "unnest": { "kind": true } })).is_err());
    assert!(compile("sqlite", json!({ "by": ["tags"], "unnest": { "tags": true } })).is_err());
}
