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

// Raw SQL sweep (I-3): JSON text order, a keyed array element, and keysetAfter across nulls.

#[test]
fn orders_by_the_text_at_the_path_in_byte_order() {
    let sql = compile(
        "postgresql",
        json!({ "orderBy": [
            { "meta": { "path": ["name"], "sort": "asc", "as": "text", "collation": "bytes" } },
            { "id": "asc" }
        ] }),
    )
    .unwrap();
    assert!(
        sql.contains(r##"ORDER BY (("Doc"."meta"#>>ARRAY[$1]::text[])) COLLATE "C" ASC, "Doc"."id" ASC"##),
        "{sql}"
    );
}

#[test]
fn orders_by_text_in_the_database_collation() {
    let sql = compile(
        "postgresql",
        json!({ "orderBy": [{ "meta": { "path": ["name"], "sort": "desc", "as": "text" } }] }),
    )
    .unwrap();
    assert!(
        sql.contains(r##"ORDER BY ("Doc"."meta"#>>ARRAY[$1]::text[]) DESC"##),
        "{sql}"
    );
}

#[test]
fn a_collation_needs_text_order() {
    let err = compile(
        "postgresql",
        json!({ "orderBy": [{ "meta": { "path": ["name"], "sort": "asc", "collation": "bytes" } }] }),
    )
    .unwrap_err();
    assert!(err.contains("needs `as: 'text'`"), "{err}");
}

#[test]
fn selects_an_array_element_by_a_bound_key_and_value() {
    let sql = compile(
        "postgresql",
        json!({ "orderBy": [{ "meta": {
            "path": ["transactions"],
            "elementWhere": { "key": "id", "equals": "tx'1", "path": ["status"] },
            "sort": "asc", "as": "text", "collation": "bytes"
        } }] }),
    )
    .unwrap();
    assert!(
        sql.contains(
            r##"ORDER BY ((jsonb_path_query_first(("Doc"."meta"#>ARRAY[$1]::text[])::jsonb, 'strict $[*] ? (exists (@.keyvalue() ? (@.key == $k && @.value == $v)))', jsonb_build_object('k', $2::text, 'v', $3::text), true)#>>ARRAY[$4]::text[])) COLLATE "C" ASC"##
        ),
        "{sql}"
    );
    // The key and the value are parameters, never part of the SQL text.
    assert!(sql.contains(r#"const(String("tx'1"))"#), "{sql}");
    assert!(!sql.contains("tx'1'"), "{sql}");
}

fn keyset(sort: &str, after: Value) -> Result<String, String> {
    compile(
        "postgresql",
        json!({
            "orderBy": [
                { "meta": { "path": ["name"], "sort": sort, "as": "text", "collation": "bytes" } },
                { "id": sort }
            ],
            "keysetAfter": after,
            "take": 2
        }),
    )
}

#[test]
fn keyset_after_a_text_ascending_includes_the_nulls_after_it() {
    let sql = keyset("asc", json!(["b", 3])).unwrap();
    assert!(
        sql.contains(r##"WHERE ((((("Doc"."meta"#>>ARRAY[$1]::text[])) COLLATE "C" > $2 OR (("Doc"."meta"#>>ARRAY[$3]::text[])) COLLATE "C" IS NULL)) OR ((("Doc"."meta"#>>ARRAY[$4]::text[])) COLLATE "C" = $5 AND "Doc"."id" > $6)) ORDER BY"##),
        "{sql}"
    );
}

#[test]
fn keyset_after_a_null_ascending_stays_among_the_nulls() {
    let sql = keyset("asc", json!([null, 3])).unwrap();
    assert!(
        sql.contains(r##"WHERE ((1=0) OR ((("Doc"."meta"#>>ARRAY[$1]::text[])) COLLATE "C" IS NULL AND "Doc"."id" > $2)) ORDER BY"##),
        "{sql}"
    );
}

#[test]
fn keyset_descending_puts_the_nulls_first() {
    let sql = keyset("desc", json!([null, 3])).unwrap();
    assert!(
        sql.contains(r##"WHERE (((("Doc"."meta"#>>ARRAY[$1]::text[])) COLLATE "C" IS NOT NULL) OR ((("Doc"."meta"#>>ARRAY[$2]::text[])) COLLATE "C" IS NULL AND "Doc"."id" < $3)) ORDER BY"##),
        "{sql}"
    );
    let sql = keyset("desc", json!(["b", 3])).unwrap();
    assert!(
        sql.contains(r##"WHERE (((("Doc"."meta"#>>ARRAY[$1]::text[])) COLLATE "C" < $2) OR ((("Doc"."meta"#>>ARRAY[$3]::text[])) COLLATE "C" = $4 AND "Doc"."id" < $5)) ORDER BY"##),
        "{sql}"
    );
}

#[test]
fn keyset_refuses_a_jsonb_value_key_and_nondefault_nulls() {
    let err = compile(
        "postgresql",
        json!({ "orderBy": [{ "meta": { "path": ["name"], "sort": "asc" } }, { "id": "asc" }], "keysetAfter": ["b", 1] }),
    )
    .unwrap_err();
    assert!(err.contains("JSON text"), "{err}");
    let err = compile(
        "postgresql",
        json!({
            "orderBy": [{ "meta": { "path": ["name"], "sort": "asc", "nulls": "first", "as": "text" } }, { "id": "asc" }],
            "keysetAfter": ["b", 1]
        }),
    )
    .unwrap_err();
    assert!(err.contains("JSON text"), "{err}");
}

#[test]
fn keyset_refuses_a_non_string_text_position() {
    let err = keyset("asc", json!([7, 3])).unwrap_err();
    assert!(err.contains("takes a string or null"), "{err}");
}

#[test]
fn rows_without_a_nullable_key_keep_the_row_comparison() {
    let sql = compile(
        "postgresql",
        json!({ "orderBy": [{ "id": "asc" }], "keysetAfter": [3], "take": 2 }),
    )
    .unwrap();
    assert!(sql.contains(r#"("Doc"."id") > ($1)"#), "{sql}");
}
