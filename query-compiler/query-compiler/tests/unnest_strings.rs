//! Prisma Lossless fork (H-12 P2): `groupBy` over the strings at a JSON path (`unnest` path form).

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

fn compile_on(
    provider: &str,
    model_name: &str,
    action: &str,
    arguments: Value,
    selection: Value,
) -> Result<String, String> {
    compile_inner(provider, model_name, action, arguments, selection)
}

fn compile_inner(
    provider: &str,
    model_name: &str,
    action: &str,
    arguments: Value,
    selection: Value,
) -> Result<String, String> {
    let model = MODELS;
    let schema = format!("datasource db {{\n  provider = \"{provider}\"\n}}\n{model}");
    let schema = psl::validate_without_extensions(schema.into());
    assert!(!schema.diagnostics.has_errors(), "{:?}", schema.diagnostics);
    let query_schema = Arc::new(query_core::schema::build(Arc::new(schema), true));

    let query: JsonSingleQuery = serde_json::from_value(json!({
        "modelName": model_name,
        "action": action,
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
    // The JSON protocol (Json filter values) is read from the request context, as in the compiler.
    let graph =
        query_core::with_sync_unevaluated_request_context(|| QueryGraphBuilder::new(&query_schema).build(query))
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

const MODELS: &str = r#"
model Owner {
  id    Int    @id
  name  String
  items Item[]
}

model Item {
  id      Int    @id
  doc     Json
  other   Json?
  ownerId Int?
  owner   Owner? @relation(fields: [ownerId], references: [id])
}
"#;

fn group_by(arguments: Value) -> Result<String, String> {
    compile_on("postgresql", "Item", "groupBy", arguments, json!({ "doc": true }))
}

#[test]
fn strings_at_a_path_are_grouped_filtered_and_sorted_in_byte_order() {
    let sql = group_by(json!({
        "by": ["doc"],
        "unnest": { "doc": { "path": ["tags"], "where": { "startsWith": "a", "gt": "ab" } } },
        "where": { "owner": { "is": { "name": "x" } } },
        "orderBy": [{ "doc": "asc" }],
        "take": 2
    }))
    .unwrap();

    // The key is text: mapped as a String, not as Json.
    assert!(sql.contains("dataMap { doc: String (doc) }"), "{sql}");
    // The key is computed once, in the lateral subquery over the guarded array at the path; the
    // select, the grouping, the filters and the ordering reference its column (repeating the key
    // would bind its message as distinct parameters, and PostgreSQL would reject the grouping).
    assert_eq!(
        sql.matches("CASE WHEN JSONB_TYPEOF(\"__prisma_e\".\"v\") = 'string'")
            .count(),
        1,
        "{sql}"
    );
    assert!(
        sql.contains(r##"INNER JOIN LATERAL (SELECT CASE WHEN JSONB_TYPEOF("__prisma_e"."v") = 'string' THEN "__prisma_e"."v" #>> ARRAY[]::text[] ELSE CAST(($1 || "__prisma_e"."v"::text) AS integer)::text END AS "element" FROM (SELECT jsonb_array_elements(CASE WHEN JSONB_TYPEOF(("Item"."doc"#>ARRAY[$2]::text[])::jsonb) = 'array' THEN ("Item"."doc"#>ARRAY[$3]::text[])::jsonb END) AS "v") AS "__prisma_e") AS "__prisma_unnest""##),
        "{sql}"
    );
    assert!(
        sql.contains(r##"SELECT "__prisma_unnest"."element" AS "doc""##),
        "{sql}"
    );
    // Element filters: a prefix and a cursor in byte order; grouped and sorted by the column.
    assert!(
        sql.contains(r##"starts_with("__prisma_unnest"."element", $5)"##),
        "{sql}"
    );
    assert!(
        sql.contains(r##"("__prisma_unnest"."element") COLLATE "C" > $6"##),
        "{sql}"
    );
    assert!(
        sql.contains(
            r##"GROUP BY "__prisma_unnest"."element" ORDER BY ("__prisma_unnest"."element") COLLATE "C" ASC"##
        ),
        "{sql}"
    );
    // The row where keeps its relation filter.
    assert!(sql.contains(r##""Owner""##), "{sql}");
    assert!(sql.contains("LIMIT"), "{sql}");
    // The error names the field and the path.
    assert!(
        sql.contains(r#"unnest: an element of `doc` at path [\"tags\"] is not a JSON string: "#),
        "{sql}"
    );
}

#[test]
fn an_empty_path_unnests_the_column_itself() {
    let sql = group_by(json!({ "by": ["doc"], "unnest": { "doc": { "path": [] } } })).unwrap();
    assert!(
        sql.contains(r##"jsonb_array_elements(CASE WHEN JSONB_TYPEOF("Item"."doc") = 'array' THEN "Item"."doc" END)"##),
        "{sql}"
    );
    assert!(!sql.contains("starts_with"), "{sql}");
    assert!(!sql.contains("COLLATE"), "{sql}");
}

#[test]
fn the_h7_form_is_unchanged() {
    let sql = group_by(json!({ "by": ["doc"], "unnest": { "doc": true }, "orderBy": [{ "doc": "desc" }] })).unwrap();
    assert!(sql.contains("dataMap { doc: Json (doc) }"), "{sql}");
    assert!(!sql.contains("CASE WHEN JSONB_TYPEOF(\"__prisma_unnest\""), "{sql}");
    assert!(sql.contains(r##"ORDER BY "__prisma_unnest"."element" DESC"##), "{sql}");
}

#[test]
fn path_form_refusals() {
    let err = group_by(json!({
        "by": ["doc"],
        "unnest": { "doc": { "path": ["tags"] } },
        "orderBy": [{ "doc": "desc" }]
    }))
    .unwrap_err();
    assert!(
        err.contains("`orderBy`: the strings unnested from `doc` sort ascending only (byte order)."),
        "{err}"
    );

    let err = compile_on(
        "postgresql",
        "Item",
        "groupBy",
        json!({ "by": ["id"], "unnest": { "doc": { "path": ["tags"] } } }),
        json!({ "id": true }),
    )
    .unwrap_err();
    assert!(
        err.contains("`unnest` names `doc`, which is not in the by-arguments of the query."),
        "{err}"
    );

    let err = group_by(json!({
        "by": ["doc"],
        "unnest": { "doc": { "path": ["tags"] } },
        "having": { "doc": { "path": ["x"], "equals": 1 } }
    }))
    .unwrap_err();
    assert!(err.contains("`having` cannot filter `doc`, which is unnested"), "{err}");

    let err = group_by(json!({
        "by": ["doc", "other"],
        "unnest": { "doc": { "path": ["tags"] }, "other": true }
    }))
    .unwrap_err();
    assert!(err.contains("`unnest` takes at most one field."), "{err}");

    let err = group_by(json!({ "by": ["doc"], "unnest": { "doc": { "where": { "gt": "a" } } } })).unwrap_err();
    assert!(err.contains("path"), "{err}");

    let err = compile_on(
        "sqlite",
        "Item",
        "groupBy",
        json!({ "by": ["doc"], "unnest": { "doc": { "path": ["tags"] } } }),
        json!({ "doc": true }),
    )
    .unwrap_err();
    assert!(err.contains("unnest"), "{err}");
}
