//! Prisma Lossless fork (H-3): `groupBy` over truncated `DateTime` fields.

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
    let model = if provider == "sqlite" {
        "model Event {\n  id   Int      @id\n  at   DateTime\n  kind String\n}\n"
    } else {
        "model Event {\n  id   Int      @id\n  at   DateTime\n  atz  DateTime @db.Timestamptz(6)\n  kind String\n}\n"
    };
    let schema = format!("datasource db {{\n  provider = \"{provider}\"\n}}\n{model}");
    let schema = psl::validate_without_extensions(schema.into());
    assert!(!schema.diagnostics.has_errors(), "{:?}", schema.diagnostics);
    let query_schema = Arc::new(query_core::schema::build(Arc::new(schema), true));

    let query: JsonSingleQuery = serde_json::from_value(json!({
        "modelName": "Event",
        "action": "groupBy",
        "query": {
            "arguments": arguments,
            "selection": { "at": true, "kind": true, "_count": { "selection": { "_all": true } } }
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
fn groups_selects_and_orders_by_the_bucket() {
    let sql = compile(
        "postgresql",
        json!({ "by": ["at", "kind"], "truncate": { "at": "day" }, "orderBy": [{ "at": "desc" }, { "kind": "asc" }] }),
    )
    .unwrap();
    assert!(sql.contains(r#"date_trunc('day', "Event"."at") AS "at""#), "{sql}");
    assert!(
        sql.contains(r#"GROUP BY date_trunc('day', "Event"."at"), "Event"."kind""#),
        "{sql}"
    );
    assert!(
        sql.contains(r#"ORDER BY date_trunc('day', "Event"."at") DESC, "Event"."kind" ASC"#),
        "{sql}"
    );
    assert!(sql.contains(r#"COUNT(*)"#), "{sql}");
}

#[test]
fn timestamptz_is_truncated_in_utc() {
    let sql = compile("postgresql", json!({ "by": ["atz"], "truncate": { "atz": "hour" } }));
    // The selection names `at`, which is not grouped by: refused as in stock Prisma.
    assert!(sql.unwrap_err().contains("by-arguments"));

    let sql = compile(
        "postgresql",
        json!({ "by": ["at", "kind", "atz"], "truncate": { "atz": "hour", "at": "month" } }),
    )
    .unwrap();
    assert!(
        sql.contains(
            r#"GROUP BY date_trunc('month', "Event"."at"), "Event"."kind", date_trunc('hour', "Event"."atz", 'UTC')"#
        ),
        "{sql}"
    );
}

#[test]
fn refuses_inconsistent_truncation() {
    let err = compile(
        "postgresql",
        json!({ "by": ["kind", "at"], "truncate": { "atz": "day" } }),
    )
    .unwrap_err();
    assert!(
        err.contains("`truncate` names `atz`, which is not in the by-arguments"),
        "{err}"
    );

    let err = compile(
        "postgresql",
        json!({ "by": ["at", "kind"], "truncate": { "at": "day" }, "having": { "at": { "gt": { "$type": "DateTime", "value": "2020-01-01T00:00:00.000Z" } } } }),
    )
    .unwrap_err();
    assert!(err.contains("`having` cannot filter `at`, which is truncated"), "{err}");

    let err = compile(
        "postgresql",
        json!({ "by": ["at", "kind"], "truncate": { "at": "fortnight" } }),
    )
    .unwrap_err();
    assert!(err.contains("fortnight") || err.contains("truncate"), "{err}");
}

#[test]
fn sqlite_does_not_offer_truncate() {
    let err = compile("sqlite", json!({ "by": ["at", "kind"], "truncate": { "at": "day" } })).unwrap_err();
    assert!(err.contains("truncate"), "{err}");
}
