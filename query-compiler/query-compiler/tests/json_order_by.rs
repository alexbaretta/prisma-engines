//! Prisma Lossless fork (H-5): orderBy and cursor on a value inside a Json field (PostgreSQL).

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
    let schema =
        format!("datasource db {{\n  provider = \"{provider}\"\n}}\nmodel Doc {{\n  id   Int  @id\n  meta Json\n}}\n");
    let schema = psl::validate_without_extensions(schema.into());
    assert!(!schema.diagnostics.has_errors(), "{:?}", schema.diagnostics);
    let query_schema = Arc::new(query_core::schema::build(Arc::new(schema), true));

    let query: JsonSingleQuery = serde_json::from_value(json!({
        "modelName": "Doc",
        "action": "findMany",
        "query": { "arguments": arguments, "selection": { "$scalars": true } }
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
fn orders_by_the_jsonb_value_at_the_path() {
    let sql = compile(
        "postgresql",
        json!({ "orderBy": [{ "meta": { "path": ["rank", "score"], "sort": "desc", "nulls": "last" } }] }),
    )
    .unwrap();
    assert!(
        sql.contains(r##"ORDER BY ("Doc"."meta"#>ARRAY[$1, $2]::text[])::jsonb DESC NULLS LAST"##),
        "{sql}"
    );
    assert!(
        sql.contains(r#"const(String("rank")), const(String("score"))"#),
        "{sql}"
    );
}

#[test]
fn a_cursor_compares_the_cursor_rows_value_at_the_path() {
    let sql = compile(
        "postgresql",
        json!({ "orderBy": [{ "meta": { "path": ["rank"], "sort": "asc" } }], "cursor": { "id": 3 }, "take": 2 }),
    )
    .unwrap();
    // The cursor condition compares the path value with the cursor row's, NULLs included.
    assert!(
        sql.contains(r##"("Doc"."meta"#>ARRAY[$1]::text[])::jsonb >= (SELECT ("Doc"."meta"#>ARRAY[$2]::text[])::jsonb FROM "Doc" WHERE ("Doc"."id") = ($3))"##),
        "{sql}"
    );
    assert!(sql.contains("IS NULL"), "{sql}");
}

#[test]
fn sqlite_does_not_offer_the_shape() {
    let err = compile(
        "sqlite",
        json!({ "orderBy": [{ "meta": { "path": ["rank"], "sort": "asc" } }] }),
    )
    .unwrap_err();
    assert!(err.contains("path") || err.contains("orderBy"), "{err}");
}
