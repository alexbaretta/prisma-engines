//! Prisma Lossless fork (H-4): `_elementCount` and `_elementSum` over JSON array elements.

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

fn compile(provider: &str, action: &str, arguments: Value, selection: Value) -> Result<String, String> {
    let model = "model Order {\n  id    Int    @id\n  lines Json?\n  kind  String\n}\n";
    let schema = format!("datasource db {{\n  provider = \"{provider}\"\n}}\n{model}");
    let schema = psl::validate_without_extensions(schema.into());
    assert!(!schema.diagnostics.has_errors(), "{:?}", schema.diagnostics);
    let query_schema = Arc::new(query_core::schema::build(Arc::new(schema), true));

    let query: JsonSingleQuery = serde_json::from_value(json!({
        "modelName": "Order",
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
fn aggregate_counts_and_sums_elements_without_multiplying_rows() {
    let sql = compile(
        "postgresql",
        "aggregate",
        json!({ "elementPath": { "lines": ["amount"] } }),
        json!({
            "_count": { "selection": { "_all": true } },
            "_elementCount": { "selection": { "lines": true } },
            "_elementSum": { "selection": { "lines": true } }
        }),
    )
    .unwrap();
    assert!(sql.contains(r#"COUNT(*) AS "_count$_all""#), "{sql}");
    assert!(
        sql.contains(r#"COALESCE(SUM(jsonb_array_length(CASE WHEN JSONB_TYPEOF("lines") = 'array' THEN "lines" END)), 0) AS "_elementCount$lines""#),
        "{sql}"
    );
    assert!(
        sql.contains(r#"SUM((SELECT SUM(("__prisma_e"."v" #>> ARRAY[$1]::text[])::numeric) FROM jsonb_array_elements(CASE WHEN JSONB_TYPEOF("lines") = 'array' THEN "lines" END) AS "__prisma_e"("v"))) AS "_elementSum$lines""#),
        "{sql}"
    );
    assert!(sql.contains(r#"const(String("amount"))"#), "{sql}");
    // No lateral join: the row count is unchanged.
    assert!(!sql.contains("LATERAL"), "{sql}");
}

#[test]
fn without_a_path_the_elements_are_summed() {
    let sql = compile(
        "postgresql",
        "aggregate",
        json!({}),
        json!({ "_elementSum": { "selection": { "lines": true } } }),
    )
    .unwrap();
    assert!(sql.contains(r#"#>> ARRAY[]::text[]"#), "{sql}");
}

#[test]
fn group_by_aggregates_elements_per_group() {
    let sql = compile(
        "postgresql",
        "groupBy",
        json!({ "by": ["kind"], "elementPath": { "lines": ["qty"] } }),
        json!({
            "kind": true,
            "_elementCount": { "selection": { "lines": true } },
            "_elementSum": { "selection": { "lines": true } }
        }),
    )
    .unwrap();
    assert!(
        sql.contains(r#"jsonb_array_length(CASE WHEN JSONB_TYPEOF("Order"."lines") = 'array'"#),
        "{sql}"
    );
    assert!(sql.contains(r#"AS "_elementSum$lines""#), "{sql}");
    assert!(sql.contains(r#"GROUP BY "Order"."kind""#), "{sql}");
}

#[test]
fn refusals() {
    let err = compile(
        "postgresql",
        "aggregate",
        json!({ "elementPath": { "lines": ["amount"] } }),
        json!({ "_elementCount": { "selection": { "lines": true } } }),
    )
    .unwrap_err();
    assert!(
        err.contains("`elementPath` names `lines`, which `_elementSum` does not select."),
        "{err}"
    );

    // PostgreSQL only.
    assert!(
        compile(
            "sqlite",
            "aggregate",
            json!({}),
            json!({ "_elementSum": { "selection": { "lines": true } } }),
        )
        .is_err()
    );
}
