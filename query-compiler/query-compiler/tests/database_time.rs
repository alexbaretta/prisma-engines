//! Prisma Lossless fork (feature A, H-13): positions and connectors where a database time is
//! refused, and the two instants. The accepted positions are covered by the `database-time-*` snapshots
//! in `queries.rs`.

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

const POSTGRES_SCHEMA: &str = r#"
datasource db {
  provider = "postgresql"
}

model Token {
  id        BigInt     @id @default(autoincrement())
  expiresAt DateTime   @db.Timestamptz(6)
  seenAt    DateTime?
  opensAt   DateTime?  @db.Time
  history   DateTime[]
  doc       Json
}

model Stamp {
  at   DateTime @id
  note String
}
"#;

fn sqlite_schema() -> String {
    r#"
datasource db {
  provider = "sqlite"
}

model Token {
  id        Int      @id @default(autoincrement())
  expiresAt DateTime
}
"#
    .to_owned()
}

fn cockroach_schema() -> String {
    r#"
datasource db {
  provider = "cockroachdb"
}

model Token {
  id        BigInt   @id @default(autoincrement())
  expiresAt DateTime @db.Timestamptz(6)
}
"#
    .to_owned()
}

/// `Prisma.statementTime()`.
fn clock() -> Value {
    json!({ "$type": "DatabaseTime", "value": { "instant": "statement" } })
}

/// `Prisma.transactionTime()`.
fn transaction_time() -> Value {
    json!({ "$type": "DatabaseTime", "value": { "instant": "transaction" } })
}

fn single_line(plan: &str) -> String {
    plan.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Compiles `query` against `schema`; `Err` carries the validation or query-building error.
fn compile(schema: &str, family: SqlFamily, query: Value) -> Result<String, String> {
    let schema = psl::validate_without_extensions(schema.into());
    assert!(!schema.diagnostics.has_errors(), "{:?}", schema.diagnostics);
    let query_schema = Arc::new(query_core::schema::build(Arc::new(schema), true));

    let query: JsonSingleQuery = serde_json::from_value(query).unwrap();
    let doc = RequestBody::Json(JsonBody::Single(query))
        .into_doc(&query_schema)
        .map_err(|err| err.to_string())?;
    let QueryDocument::Single(query) = doc else {
        panic!("expected a single query");
    };
    let graph = QueryGraphBuilder::new(&query_schema)
        .build(query)
        .map_err(|err| format!("{err:?}"))?;

    let connection_info = ConnectionInfo::External(ExternalConnectionInfo::new(family, None, None, true));
    let ctx = Context::new(&connection_info, None);
    let expr = match family {
        SqlFamily::Sqlite => query_compiler::translate(graph, &SqlQueryBuilder::<Sqlite<'_>>::new(ctx)),
        _ => query_compiler::translate(graph, &SqlQueryBuilder::<Postgres<'_>>::new(ctx)),
    }
    .map_err(|err| err.to_string())?;

    Ok(expr.pretty_print(false, 80).unwrap())
}

fn find_tokens(filter: Value) -> Value {
    json!({
        "modelName": "Token",
        "action": "findMany",
        "query": { "arguments": { "where": filter }, "selection": { "$scalars": true } }
    })
}

fn assert_rejected(result: Result<String, String>, expected: &str) {
    match result {
        Ok(plan) => panic!("expected an error containing {expected:?}, got a plan:\n{plan}"),
        Err(err) => assert!(
            err.contains(expected),
            "expected an error containing {expected:?}, got: {err}"
        ),
    }
}

#[test]
fn compiles_the_clock_in_an_accepted_position() {
    let plan = compile(
        POSTGRES_SCHEMA,
        SqlFamily::Postgres,
        find_tokens(json!({ "expiresAt": { "gt": clock() } })),
    )
    .unwrap();
    // One clock per statement (F-1): the statement defines the clock's CTE and the filter reads it.
    let sql = plan.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        sql.contains(r#"WITH "__prisma_clock" AS (SELECT clock_timestamp() AS "statement_timestamp") SELECT"#),
        "{plan}"
    );
    assert!(
        sql.contains(r#""Token"."expiresAt" > (SELECT "__prisma_clock"."statement_timestamp" FROM "__prisma_clock")"#),
        "{plan}"
    );
}

#[test]
fn rejects_the_clock_in_in_and_not_in() {
    for op in ["in", "notIn"] {
        let result = compile(
            POSTGRES_SCHEMA,
            SqlFamily::Postgres,
            find_tokens(json!({ "expiresAt": { op: [clock()] } })),
        );
        assert_rejected(result, "Invalid argument type");
    }
}

#[test]
fn rejects_the_clock_for_non_datetime_fields() {
    let result = compile(
        POSTGRES_SCHEMA,
        SqlFamily::Postgres,
        find_tokens(json!({ "id": { "gt": clock() } })),
    );
    assert_rejected(result, "Invalid argument type");
}

#[test]
fn rejects_the_clock_for_list_fields() {
    let result = compile(
        POSTGRES_SCHEMA,
        SqlFamily::Postgres,
        find_tokens(json!({ "history": { "has": clock() } })),
    );
    assert_rejected(result, "Invalid argument type");
}

#[test]
fn rejects_the_clock_as_json_data() {
    let result = compile(
        POSTGRES_SCHEMA,
        SqlFamily::Postgres,
        json!({
            "modelName": "Token",
            "action": "createOne",
            "query": {
                "arguments": { "data": { "expiresAt": clock(), "doc": clock() } },
                "selection": { "$scalars": true }
            }
        }),
    );
    assert_rejected(result, "Invalid argument type");
}

#[test]
fn rejects_the_clock_for_identifier_fields() {
    let result = compile(
        POSTGRES_SCHEMA,
        SqlFamily::Postgres,
        json!({
            "modelName": "Stamp",
            "action": "createOne",
            "query": {
                "arguments": { "data": { "at": clock(), "note": "x" } },
                "selection": { "$scalars": true }
            }
        }),
    );
    assert_rejected(result, "Invalid argument type");
}

#[test]
fn rejects_a_plain_object_that_imitates_the_clock() {
    let result = compile(
        POSTGRES_SCHEMA,
        SqlFamily::Postgres,
        find_tokens(json!({ "expiresAt": { "gt": { "offsetSeconds": { "$type": "Decimal", "value": "1" } } } })),
    );
    assert_rejected(result, "Invalid argument type");
}

#[test]
fn rejects_a_json_comparison_without_a_path() {
    let result = compile(
        POSTGRES_SCHEMA,
        SqlFamily::Postgres,
        find_tokens(json!({ "doc": { "gt": clock() } })),
    );
    assert_rejected(result, "requires a `path`");
}

#[test]
fn rejects_time_columns() {
    let result = compile(
        POSTGRES_SCHEMA,
        SqlFamily::Postgres,
        find_tokens(json!({ "opensAt": { "gt": clock() } })),
    );
    assert_rejected(result, "@db.Time");
}

#[test]
fn rejects_sqlite_and_cockroachdb() {
    let query = find_tokens(json!({ "expiresAt": { "gt": clock() } }));
    assert_rejected(
        compile(&sqlite_schema(), SqlFamily::Sqlite, query.clone()),
        "supported only on PostgreSQL",
    );
    assert_rejected(
        compile(&cockroach_schema(), SqlFamily::Postgres, query),
        "supported only on PostgreSQL",
    );
}

#[test]
fn compiles_transaction_time_as_now_without_the_statement_cte() {
    let plan = compile(
        POSTGRES_SCHEMA,
        SqlFamily::Postgres,
        find_tokens(json!({ "expiresAt": { "gt": transaction_time() }, "seenAt": { "lte": transaction_time() } })),
    )
    .unwrap();
    let sql = single_line(&plan);
    // `timestamptz` gets `now()`, Prisma's `timestamp(3)` gets UTC wall-clock time.
    assert!(sql.contains(r#""Token"."expiresAt" > now()"#), "{plan}");
    assert!(
        sql.contains(r#""Token"."seenAt" <= (now() AT TIME ZONE 'UTC')"#),
        "{plan}"
    );
    assert!(!sql.contains("__prisma_clock"), "{plan}");
}

#[test]
fn compiles_both_instants_in_one_statement() {
    let plan = compile(
        POSTGRES_SCHEMA,
        SqlFamily::Postgres,
        find_tokens(json!({
            "expiresAt": { "gt": clock() },
            "seenAt": {
                "lte": {
                    "$type": "DatabaseTime",
                    "value": { "instant": "transaction", "offsetSeconds": { "$type": "Decimal", "value": "-30" } }
                }
            }
        })),
    )
    .unwrap();
    let sql = single_line(&plan);
    assert!(
        sql.contains(r#"WITH "__prisma_clock" AS (SELECT clock_timestamp()"#),
        "{plan}"
    );
    assert!(
        sql.contains(r#""Token"."expiresAt" > (SELECT "__prisma_clock"."statement_timestamp" FROM "__prisma_clock")"#),
        "{plan}"
    );
    assert!(
        sql.contains(r#""Token"."seenAt" <= ((now() + make_interval(secs => $1)) AT TIME ZONE 'UTC')"#),
        "{plan}"
    );
}

#[test]
fn rejects_a_database_time_without_an_instant() {
    let result = compile(
        POSTGRES_SCHEMA,
        SqlFamily::Postgres,
        find_tokens(json!({ "expiresAt": { "gt": { "$type": "DatabaseTime", "value": {} } } })),
    );
    assert!(
        result.is_err(),
        "a database time without an instant must be refused: {result:?}"
    );
}

#[test]
fn rejects_an_unknown_instant() {
    let result = compile(
        POSTGRES_SCHEMA,
        SqlFamily::Postgres,
        find_tokens(json!({ "expiresAt": { "gt": { "$type": "DatabaseTime", "value": { "instant": "wall" } } } })),
    );
    assert_rejected(result, "Unknown database time instant `wall`");
}

#[test]
fn rejects_a_plain_object_that_imitates_a_database_time() {
    let result = compile(
        POSTGRES_SCHEMA,
        SqlFamily::Postgres,
        find_tokens(json!({ "expiresAt": { "gt": { "instant": "transaction" } } })),
    );
    assert_rejected(result, "Invalid argument type");
}

#[test]
fn names_the_api_in_refusals() {
    let query = find_tokens(json!({ "expiresAt": { "gt": transaction_time() } }));
    assert_rejected(
        compile(&sqlite_schema(), SqlFamily::Sqlite, query),
        "`Prisma.transactionTime()` is supported only on PostgreSQL",
    );
    assert_rejected(
        compile(
            POSTGRES_SCHEMA,
            SqlFamily::Postgres,
            find_tokens(json!({ "opensAt": { "gt": clock() } })),
        ),
        "`Prisma.statementTime()` cannot be used with the `@db.Time` field `opensAt`",
    );
}
