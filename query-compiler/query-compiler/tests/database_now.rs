//! Prisma Lossless fork (H-9): on PostgreSQL `@default(now())` and `@updatedAt` are the database's
//! transaction time (`now()`), not a value the client generates.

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

const MODEL: &str = r#"
model Item {
  id        Int      @id
  name      String
  createdAt DateTime @default(now()) @db.Timestamptz(6)
  seenAt    DateTime @default(now())
  updatedAt DateTime @updatedAt
}
"#;

fn compile(provider: &str, query: Value) -> String {
    let schema = format!("datasource db {{\n  provider = \"{provider}\"\n}}\n{MODEL}");
    let schema = if provider == "sqlite" {
        schema.replace(" @db.Timestamptz(6)", "")
    } else {
        schema
    };
    let schema = psl::validate_without_extensions(schema.into());
    assert!(!schema.diagnostics.has_errors(), "{:?}", schema.diagnostics);
    let query_schema = Arc::new(query_core::schema::build(Arc::new(schema), true));

    let query: JsonSingleQuery = serde_json::from_value(query).unwrap();
    let QueryDocument::Single(query) = RequestBody::Json(JsonBody::Single(query))
        .into_doc(&query_schema)
        .unwrap()
    else {
        panic!("expected a single query");
    };
    // As the compiler does: `@updatedAt` gets the unevaluated `now()` of the request.
    let graph =
        query_core::with_sync_unevaluated_request_context(|| QueryGraphBuilder::new(&query_schema).build(query))
            .unwrap();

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
    .unwrap();
    expr.pretty_print(false, 400)
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn action(action: &str, arguments: Value) -> Value {
    json!({ "modelName": "Item", "action": action, "query": { "arguments": arguments, "selection": { "$scalars": true } } })
}

const NOW_UTC: &str = "(now() AT TIME ZONE 'UTC')";

#[test]
fn create_uses_the_transaction_time() {
    let plan = compile(
        "postgresql",
        action("createOne", json!({ "data": { "id": 1, "name": "a" } })),
    );
    // timestamptz: now(); timestamp(3): UTC wall-clock time; nothing generated in the client.
    assert!(
        plan.contains(&format!(
            r#"("id","name","createdAt","seenAt","updatedAt") VALUES ($1,$2,now(),{NOW_UTC},{NOW_UTC})"#
        )),
        "{plan}"
    );
    assert!(
        !plan.contains("now()\n") && !plan.contains("= now()"),
        "no client binding: {plan}"
    );
    assert!(!plan.contains("var(@generated"), "{plan}");
}

#[test]
fn create_many_and_upsert_use_the_transaction_time() {
    let plan = compile(
        "postgresql",
        action(
            "createMany",
            json!({ "data": [{ "id": 1, "name": "a" }, { "id": 2, "name": "b" }] }),
        ),
    );
    assert_eq!(plan.matches("now()").count(), 6, "{plan}");
    assert!(!plan.contains("var(@generated"), "{plan}");

    let plan = compile(
        "postgresql",
        action(
            "upsertOne",
            json!({ "where": { "id": 1 }, "create": { "id": 1, "name": "a" }, "update": { "name": "b" } }),
        ),
    );
    assert!(plan.contains(&format!(r#""updatedAt" = {NOW_UTC}"#)), "{plan}");
    assert!(!plan.contains("var(@generated"), "{plan}");
}

#[test]
fn update_sets_updated_at_to_the_transaction_time() {
    let plan = compile(
        "postgresql",
        action("updateOne", json!({ "where": { "id": 1 }, "data": { "name": "b" } })),
    );
    assert!(plan.contains(&format!(r#""updatedAt" = {NOW_UTC}"#)), "{plan}");

    let plan = compile("postgresql", action("updateMany", json!({ "data": { "name": "b" } })));
    assert!(plan.contains(&format!(r#""updatedAt" = {NOW_UTC}"#)), "{plan}");
}

#[test]
fn an_explicit_value_is_kept() {
    let plan = compile(
        "postgresql",
        action(
            "createOne",
            json!({ "data": { "id": 1, "name": "a", "createdAt": { "$type": "DateTime", "value": "2020-01-01T00:00:00.000Z" } } }),
        ),
    );
    assert!(
        plan.contains(&format!(r#"VALUES ($1,$2,$3,{NOW_UTC},{NOW_UTC})"#)),
        "{plan}"
    );
}

#[test]
fn sqlite_keeps_the_client_generated_value() {
    let plan = compile(
        "sqlite",
        action("createOne", json!({ "data": { "id": 1, "name": "a" } })),
    );
    assert!(plan.contains("now()"), "{plan}");
    assert!(plan.contains("var(@generated$row0$createdAt as DateTime)"), "{plan}");
    assert!(!plan.contains("AT TIME ZONE"), "{plan}");
}
