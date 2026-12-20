//! Prisma Lossless fork (H-12 P3): `_coalesce` orderings, `keysetAfter` and `orStrategy: { union }`.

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
    // SQLite has no Timestamptz: the same models without the native types.
    let model = if provider == "sqlite" {
        MODELS
            .replace(" @db.Timestamptz(3)", "")
            .replace(" @db.Timestamptz(6)", "")
    } else {
        MODELS.to_owned()
    };
    // relationJoins: the join strategy is offered (the union renders in both strategies).
    let schema = format!(
        "generator client {{\n  provider        = \"prisma-client\"\n  previewFeatures = [\"relationJoins\"]\n}}\ndatasource db {{\n  provider = \"{provider}\"\n}}\n{model}"
    );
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
  id       Int       @id
  name     String
  attempts Attempt[]
}

model Attempt {
  id      String    @id @map("attempt_id")
  scopeId String
  aAt     DateTime? @db.Timestamptz(3)
  bAt     DateTime? @db.Timestamptz(3)
  fineAt  DateTime? @db.Timestamptz(6)
  n       Int
  ownerId Int?
  owner   Owner?    @relation(fields: [ownerId], references: [id])
}

model Pair {
  a   Int
  b   Int
  aAt DateTime?
  bAt DateTime?

  @@id([a, b])
}
"#;

/// findMany with the query strategy (the join strategy is the fork's default with relationJoins).
fn find_many(model: &str, mut arguments: Value) -> Result<String, String> {
    arguments
        .as_object_mut()
        .unwrap()
        .entry("relationLoadStrategy")
        .or_insert(json!("query"));
    compile_on("postgresql", model, "findMany", arguments, json!({ "$scalars": true }))
}

fn coalesce(sort: &str) -> Value {
    json!({ "_coalesce": { "fields": ["aAt", "bAt"], "sort": sort } })
}

fn date(value: &str) -> Value {
    json!({ "$type": "DateTime", "value": value })
}

fn union_args() -> Value {
    json!({
        "where": { "scopeId": "s", "OR": [{ "aAt": { "not": null } }, { "bAt": { "not": null }, "aAt": null }] },
        "orderBy": [coalesce("asc"), { "id": "asc" }],
        "keysetAfter": [date("2026-01-01T00:00:00.123Z"), "x"],
        "orStrategy": { "union": [
            { "orderBy": [{ "aAt": "asc" }, { "id": "asc" }] },
            { "orderBy": [{ "bAt": "asc" }, { "id": "asc" }] }
        ] },
        "take": 10
    })
}

fn with(mut base: Value, extra: Value) -> Value {
    base.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    base
}

#[test]
fn union_branches_page_by_their_own_keys() {
    let sql = find_many("Attempt", union_args()).unwrap();
    // Outer statement: the full where, the coalesce null exclusion, the root keyset and the union.
    assert!(
        sql.contains(r##"("Attempt"."aAt" IS NOT NULL OR "Attempt"."bAt" IS NOT NULL)"##),
        "{sql}"
    );
    assert!(
        sql.contains(r##"(COALESCE("Attempt"."aAt", "Attempt"."bAt"),"Attempt"."attempt_id") > ($2,$3)"##),
        "{sql}"
    );
    // Branch 0: its OR branch, its own keyset on (aAt, id), its order and LIMIT take.
    assert!(
        sql.contains(r##"("Attempt"."attempt_id") IN (SELECT "__prisma_branch0"."attempt_id" FROM (SELECT "Attempt"."attempt_id" FROM "Attempt" WHERE ("Attempt"."scopeId" = $4 AND "Attempt"."aAt" IS NOT NULL AND ("Attempt"."aAt","Attempt"."attempt_id") > ($5,$6)) ORDER BY "Attempt"."aAt" ASC, "Attempt"."attempt_id" ASC LIMIT $7) AS "__prisma_branch0" UNION ALL "##),
        "{sql}"
    );
    // Branch 1 on (bAt, id).
    assert!(
        sql.contains(r##"SELECT "__prisma_branch1"."attempt_id" FROM (SELECT "Attempt"."attempt_id" FROM "Attempt" WHERE ("Attempt"."scopeId" = $8 AND ("Attempt"."bAt" IS NOT NULL AND "Attempt"."aAt" IS NULL) AND ("Attempt"."bAt","Attempt"."attempt_id") > ($9,$10)) ORDER BY "Attempt"."bAt" ASC, "Attempt"."attempt_id" ASC LIMIT $11) AS "__prisma_branch1")"##),
        "{sql}"
    );
    // The statement keeps the root order and take.
    assert!(
        sql.contains(
            r##"ORDER BY COALESCE("Attempt"."aAt", "Attempt"."bAt") ASC, "Attempt"."attempt_id" ASC LIMIT $12"##
        ),
        "{sql}"
    );
    assert!(sql.contains("const(DateTime(2026-01-01T00:00:00.123+00:00))"), "{sql}");
}

#[test]
fn descending_keysets_and_unions_without_a_keyset() {
    let sql = find_many(
        "Attempt",
        json!({ "orderBy": [coalesce("desc"), { "id": "desc" }], "keysetAfter": [date("2026-01-01T00:00:00Z"), "x"] }),
    )
    .unwrap();
    assert!(
        sql.contains(r##"(COALESCE("Attempt"."aAt", "Attempt"."bAt"),"Attempt"."attempt_id") < ($1,$2)"##),
        "{sql}"
    );
    assert!(
        sql.contains(r##"COALESCE("Attempt"."aAt", "Attempt"."bAt") DESC"##),
        "{sql}"
    );

    let mut args = union_args();
    args.as_object_mut().unwrap().remove("keysetAfter");
    let sql = find_many("Attempt", args).unwrap();
    assert!(!sql.contains(") > ("), "{sql}");
    assert!(
        sql.contains(
            r##"WHERE ("Attempt"."scopeId" = $2 AND "Attempt"."aAt" IS NOT NULL) ORDER BY "Attempt"."aAt" ASC"##
        ),
        "{sql}"
    );
}

#[test]
fn compound_primary_keys_use_a_row_in() {
    let sql = find_many(
        "Pair",
        json!({
            "where": { "OR": [{ "aAt": { "not": null } }, { "aAt": null, "bAt": { "not": null } }] },
            "orderBy": [{ "_coalesce": { "fields": ["aAt", "bAt"], "sort": "asc" } }, { "a": "asc" }, { "b": "asc" }],
            "orStrategy": { "union": [
                { "orderBy": [{ "aAt": "asc" }, { "a": "asc" }, { "b": "asc" }] },
                { "orderBy": [{ "bAt": "asc" }, { "a": "asc" }, { "b": "asc" }] }
            ] },
            "take": 5
        }),
    )
    .unwrap();
    assert!(
        sql.contains(r##"("Pair"."a","Pair"."b") IN (SELECT "__prisma_branch0"."a", "__prisma_branch0"."b" FROM (SELECT "Pair"."a", "Pair"."b" FROM "Pair""##),
        "{sql}"
    );
}

#[test]
fn the_join_strategy_renders_the_union_too() {
    let sql = compile_on(
        "postgresql",
        "Attempt",
        "findMany",
        with(union_args(), json!({ "relationLoadStrategy": "join" })),
        json!({ "$scalars": true, "owner": { "selection": { "$scalars": true } } }),
    )
    .unwrap();
    // The outer table is aliased; the root keyset and the IN use the alias, each branch its own table.
    assert!(
        sql.contains(r##"(COALESCE("t0"."aAt", "t0"."bAt"),"t0"."attempt_id") > ("##),
        "{sql}"
    );
    assert!(
        sql.contains(r##"("t0"."attempt_id") IN (SELECT "__prisma_branch0"."attempt_id" FROM (SELECT "Attempt"."attempt_id" FROM "Attempt" WHERE ("Attempt"."scopeId" = "##),
        "{sql}"
    );
    assert!(sql.contains("UNION ALL"), "{sql}");
}

#[test]
fn refusals() {
    let keyset =
        json!({ "orderBy": [coalesce("asc"), { "id": "asc" }], "keysetAfter": [date("2026-01-01T00:00:00Z"), "x"] });
    let cases = [
        (
            with(keyset.clone(), json!({ "cursor": { "id": "x" } })),
            "`cursor` cannot be combined with a `_coalesce` ordering",
        ),
        (
            with(keyset.clone(), json!({ "skip": 1 })),
            "`keysetAfter` cannot be combined with `cursor` or `skip`.",
        ),
        (
            json!({ "orderBy": [{ "id": "asc" }], "cursor": { "id": "x" }, "keysetAfter": ["x"] }),
            "`keysetAfter` cannot be combined with `cursor` or `skip`.",
        ),
        (
            with(
                keyset.clone(),
                json!({ "orderBy": [coalesce("asc"), { "id": "desc" }] }),
            ),
            "`keysetAfter` needs every orderBy key to sort the same way",
        ),
        (
            with(keyset.clone(), json!({ "keysetAfter": ["x"] })),
            "`keysetAfter` holds 1 values for 2 orderBy keys.",
        ),
        (
            json!({ "orderBy": [{ "n": "asc" }], "keysetAfter": ["x"] }),
            "`keysetAfter[0]` does not match the type of `n` (Int).",
        ),
        (
            json!({ "orderBy": [{ "fineAt": "asc" }], "keysetAfter": [date("2026-01-01T00:00:00Z")] }),
            "`keysetAfter` cannot page by `fineAt`: @db.Timestamptz(6) holds more than millisecond precision",
        ),
        (
            json!({ "orderBy": [{ "owner": { "name": "asc" } }], "keysetAfter": ["x"] }),
            "page by plain scalar fields, `_coalesce` and JSON text",
        ),
        (
            json!({ "keysetAfter": ["x"] }),
            "`keysetAfter` and `orStrategy` need an `orderBy` to page by.",
        ),
        (
            json!({ "orderBy": [{ "_coalesce": { "fields": ["aAt", "n"], "sort": "asc" } }] }),
            "`_coalesce` needs at least one field, all of one scalar type.",
        ),
        (
            with(union_args(), json!({ "take": null })),
            "`orStrategy` needs a positive `take`.",
        ),
        (
            with(union_args(), json!({ "take": -10 })),
            "`orStrategy` needs a positive `take`.",
        ),
        (
            with(union_args(), json!({ "keysetAfter": null, "skip": 1 })),
            "`orStrategy` cannot be combined with `cursor`, `skip` or `distinct`.",
        ),
        (
            with(union_args(), json!({ "distinct": ["scopeId"] })),
            "`orStrategy` cannot be combined with `cursor`, `skip` or `distinct`.",
        ),
        (
            with(union_args(), json!({ "where": { "scopeId": "s" } })),
            "`orStrategy` needs the root `where` to hold exactly one `OR` of at least two branches.",
        ),
        (
            with(
                union_args(),
                json!({ "orStrategy": { "union": [{ "orderBy": [{ "aAt": "asc" }, { "id": "asc" }] }] } }),
            ),
            "`orStrategy.union` holds 1 branches for the 2 branches of the root `OR`.",
        ),
        (
            with(
                union_args(),
                json!({ "orStrategy": { "union": [
                { "orderBy": [{ "aAt": "asc" }, { "id": "asc" }] },
                { "orderBy": [{ "bAt": "desc" }, { "id": "asc" }] }
            ] } }),
            ),
            "`orStrategy.union[1].orderBy` must have as many keys as the root orderBy, each sorting the same way.",
        ),
        (
            with(
                union_args(),
                json!({ "orStrategy": { "union": [
                { "orderBy": [{ "aAt": "asc" }] },
                { "orderBy": [{ "bAt": "asc" }, { "id": "asc" }] }
            ] } }),
            ),
            "`orStrategy.union[0].orderBy` must have as many keys as the root orderBy, each sorting the same way.",
        ),
    ];
    for (args, expected) in cases {
        let args = {
            let mut args = args;
            args.as_object_mut().unwrap().retain(|_, value| !value.is_null());
            args
        };
        let err = find_many("Attempt", args.clone()).unwrap_err();
        assert!(err.contains(expected), "{args}: {err}");
    }
}

#[test]
fn postgresql_only() {
    for args in [
        json!({ "orderBy": [{ "id": "asc" }], "keysetAfter": ["x"] }),
        json!({ "orderBy": [{ "_coalesce": { "fields": ["aAt", "bAt"], "sort": "asc" } }] }),
    ] {
        let err = compile_on("sqlite", "Pair", "findMany", args.clone(), json!({ "$scalars": true })).unwrap_err();
        assert!(
            err.contains("keysetAfter") || err.contains("_coalesce"),
            "{args}: {err}"
        );
    }
}
