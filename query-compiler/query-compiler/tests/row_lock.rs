//! Prisma Lossless fork (raw SQL sweep, I-L): a root find's row lock (PostgreSQL).

use quaint::{
    prelude::{ConnectionInfo, ExternalConnectionInfo, SqlFamily},
    visitor::{Postgres, Sqlite},
};
use query_core::{QueryDocument, QueryGraphBuilder};
use query_structure::psl;
use request_handlers::{JsonBatchQuery, JsonBody, JsonSingleQuery, RequestBody};
use serde_json::{Value, json};
use sql_query_builder::{Context, SqlQueryBuilder};
use std::sync::Arc;

fn schema(provider: &str) -> String {
    format!(
        r#"
datasource db {{
  provider = "{provider}"
}}

generator client {{
  provider        = "prisma-client"
  previewFeatures = ["relationJoins"]
}}

model Cycle {{
  id      Int     @id
  state   String
  ownerId Int
  owner   Owner   @relation(fields: [ownerId], references: [id])
  lines   Line[]
}}

model Owner {{
  id     Int     @id
  cycles Cycle[]
}}

model Line {{
  id      Int   @id
  cycleId Int
  cycle   Cycle @relation(fields: [cycleId], references: [id])
}}
"#
    )
}

fn compile(provider: &str, action: &str, arguments: Value, selection: Value) -> Result<String, String> {
    let schema = psl::validate_without_extensions(schema(provider).into());
    assert!(!schema.diagnostics.has_errors(), "{:?}", schema.diagnostics);
    let query_schema = Arc::new(query_core::schema::build(Arc::new(schema), true));

    let query: JsonSingleQuery = serde_json::from_value(json!({
        "modelName": "Cycle",
        "action": action,
        "query": { "arguments": arguments, "selection": selection }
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

fn scalars() -> Value {
    json!({ "$scalars": true })
}

fn find(action: &str, arguments: Value) -> Result<String, String> {
    compile("postgresql", action, arguments, scalars())
}

#[test]
fn each_mode_on_each_find_locks_the_root_table_after_limit() {
    for (mode, clause) in [
        ("update", "FOR UPDATE"),
        ("noKeyUpdate", "FOR NO KEY UPDATE"),
        ("share", "FOR SHARE"),
    ] {
        // The join strategy (the default here) aliases the root table.
        for action in ["findUnique", "findUniqueOrThrow"] {
            let sql = find(action, json!({ "where": { "id": 1 }, "rowLock": mode })).unwrap();
            assert!(
                sql.contains(&format!(r#"LIMIT $2 {clause} OF "t0""#)),
                "{action}: {sql}"
            );
        }
        for action in ["findFirst", "findFirstOrThrow"] {
            let sql = find(action, json!({ "where": { "state": "open" }, "rowLock": mode })).unwrap();
            assert!(
                sql.contains(&format!(r#"LIMIT $2 {clause} OF "t0""#)),
                "{action}: {sql}"
            );
        }
        let sql = find(
            "findMany",
            json!({ "where": { "state": "open" }, "orderBy": [{ "id": "asc" }], "take": 10, "skip": 2, "rowLock": mode }),
        )
        .unwrap();
        assert!(
            sql.contains(&format!(
                r#"ORDER BY "t0"."id" ASC LIMIT $2 OFFSET $3 {clause} OF "t0""#
            )),
            "findMany: {sql}"
        );
        // The query strategy reads the root table unaliased and locks it by name.
        let sql = find(
            "findMany",
            json!({ "orderBy": [{ "id": "asc" }], "take": 10, "rowLock": mode, "relationLoadStrategy": "query" }),
        )
        .unwrap();
        assert!(
            sql.contains(&format!(r#"LIMIT $1 OFFSET $2 {clause} OF "Cycle""#)),
            "query strategy: {sql}"
        );
    }
}

#[test]
fn a_find_without_a_row_lock_has_none() {
    let sql = find("findUnique", json!({ "where": { "id": 1 } })).unwrap();
    assert!(!sql.contains(" FOR "), "{sql}");
}

#[test]
fn a_relation_filter_leaves_the_related_table_unlocked() {
    // A to-one filter joins the related table, a to-many filter is a subquery: `OF` names the root only.
    for filter in [
        json!({ "owner": { "is": { "id": 1 } } }),
        json!({ "lines": { "some": { "id": 1 } } }),
    ] {
        let sql = find(
            "findMany",
            json!({ "where": filter, "orderBy": { "id": "asc" }, "rowLock": "update" }),
        )
        .unwrap();
        assert!(sql.contains(r#"ORDER BY "t0"."id" ASC FOR UPDATE OF "t0""#), "{sql}");
        assert_eq!(sql.matches(" FOR UPDATE").count(), 1, "{sql}");
    }
}

#[test]
fn a_join_strategy_include_locks_only_the_root_alias() {
    let sql = compile(
        "postgresql",
        "findUnique",
        json!({ "where": { "id": 1 }, "rowLock": "noKeyUpdate", "relationLoadStrategy": "join" }),
        json!({ "$scalars": true, "lines": { "selection": { "$scalars": true } } }),
    )
    .unwrap();
    assert!(sql.contains(r#"LIMIT $2 FOR NO KEY UPDATE OF "t0""#), "{sql}");
    assert_eq!(sql.matches(" FOR ").count(), 1, "{sql}");
}

#[test]
fn a_query_strategy_include_reads_the_relation_unlocked() {
    let sql = compile(
        "postgresql",
        "findUnique",
        json!({ "where": { "id": 1 }, "rowLock": "share", "relationLoadStrategy": "query" }),
        json!({ "$scalars": true, "lines": { "selection": { "$scalars": true } } }),
    )
    .unwrap();
    assert_eq!(sql.matches(" FOR SHARE OF ").count(), 1, "{sql}");
}

#[test]
fn refusals_name_row_lock_and_the_other_argument() {
    let cases = [
        (
            json!({ "where": { "state": "open" }, "rowLock": "update" }),
            "`rowLock` on `findMany` needs an `orderBy`",
        ),
        (
            json!({ "orderBy": { "id": "asc" }, "take": -2, "rowLock": "update" }),
            "`rowLock` cannot be combined with a negative `take`",
        ),
        (
            json!({ "orderBy": { "id": "asc" }, "distinct": ["state"], "rowLock": "update" }),
            "`rowLock` cannot be combined with `distinct`",
        ),
        (
            json!({
                "where": { "OR": [{ "state": "a" }, { "state": "b" }] },
                "orderBy": [{ "id": "asc" }],
                "take": 2,
                "orStrategy": { "union": [{ "orderBy": [{ "id": "asc" }] }, { "orderBy": [{ "id": "asc" }] }] },
                "rowLock": "update"
            }),
            "`rowLock` cannot be combined with `orStrategy`",
        ),
    ];
    for (arguments, expected) in cases {
        let err = find("findMany", arguments.clone()).unwrap_err();
        assert!(err.contains(expected), "{arguments}: {err}");
    }
    let err = find(
        "findFirst",
        json!({ "orderBy": { "id": "asc" }, "take": -1, "rowLock": "share" }),
    )
    .unwrap_err();
    assert!(err.contains("a negative `take`"), "{err}");
}

#[test]
fn a_nested_selection_takes_no_row_lock() {
    let err = compile(
        "postgresql",
        "findUnique",
        json!({ "where": { "id": 1 } }),
        json!({ "$scalars": true, "lines": { "arguments": { "rowLock": "update" }, "selection": { "$scalars": true } } }),
    )
    .unwrap_err();
    assert!(err.contains("rowLock"), "{err}");
}

#[test]
fn sqlite_has_no_row_lock_argument() {
    let err = compile(
        "sqlite",
        "findUnique",
        json!({ "where": { "id": 1 }, "rowLock": "update" }),
        scalars(),
    )
    .unwrap_err();
    assert!(err.contains("rowLock"), "{err}");
}

#[test]
fn locking_find_uniques_are_never_compacted() {
    let schema = psl::validate_without_extensions(schema("postgresql").into());
    let query_schema = Arc::new(query_core::schema::build(Arc::new(schema), true));
    let compacts = |row_locks: [Option<&str>; 2]| {
        let batch = row_locks
            .iter()
            .enumerate()
            .map(|(id, row_lock)| {
                let mut arguments = json!({ "where": { "id": id } });
                if let Some(row_lock) = row_lock {
                    arguments["rowLock"] = json!(row_lock);
                }
                json!({ "modelName": "Cycle", "action": "findUnique", "query": { "arguments": arguments, "selection": { "$scalars": true } } })
            })
            .collect::<Vec<_>>();
        let batch: JsonBatchQuery = serde_json::from_value(json!({ "batch": batch })).unwrap();
        let QueryDocument::Multi(batch) = RequestBody::Json(JsonBody::Batch(batch))
            .into_doc(&query_schema)
            .unwrap()
        else {
            panic!("expected a batch");
        };
        batch.compact(&query_schema).is_compact()
    };
    assert!(compacts([None, None]), "control: plain findUniques compact");
    assert!(!compacts([Some("update"), Some("update")]));
    assert!(!compacts([None, Some("share")]));
}
