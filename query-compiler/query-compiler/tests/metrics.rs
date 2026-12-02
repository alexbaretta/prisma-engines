//! Prisma Lossless fork (H-12 P1): aggregate `metrics` (`_metrics`, FILTER) and the `arraySome` Json
//! filter.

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
  id      Int     @id
  qty     Int
  amount  Decimal
  big     BigInt
  ratio   Float
  doc     Json
  ownerId Int?
  owner   Owner?  @relation(fields: [ownerId], references: [id])
}
"#;

fn compile(arguments: Value, selection: Value) -> Result<String, String> {
    compile_on("postgresql", "Item", "aggregate", arguments, selection)
}

fn metric_err(metrics: Value, extra: Value) -> String {
    let mut arguments = json!({ "metrics": metrics });
    if let (Some(arguments), Some(extra)) = (arguments.as_object_mut(), extra.as_object()) {
        arguments.extend(extra.clone());
    }
    compile(arguments, json!({ "_metrics": true })).unwrap_err()
}

#[test]
fn metrics_are_filtered_aggregates_in_one_select() {
    let sql = compile(
        json!({
            "where": { "qty": { "gt": 0 } },
            "metrics": [
                { "count": true },
                { "count": true, "where": { "doc": { "path": ["state"], "equals": "paid" } } },
                { "sum": { "field": "doc", "path": ["total"] } },
                { "sum": { "field": "amount" } },
                { "elementSum": { "field": "doc", "arrayPath": ["lines"], "valuePath": ["quantity"],
                  "elementWhere": { "valuePath": ["source", "item_id"], "in": ["a", "b"] } } },
                { "count": true, "where": { "owner": { "is": { "name": "x" } } } }
            ]
        }),
        json!({ "_metrics": true, "_count": { "selection": { "_all": true } } }),
    )
    .unwrap();

    // One tuple: bigint counts (never null), nullable Decimal sums.
    assert!(
        sql.contains("_metrics: (BigInt (_metrics$0), BigInt (_metrics$1), Decimal? (_metrics$2), Decimal? (_metrics$3), Decimal? (_metrics$4), BigInt (_metrics$5))"),
        "{sql}"
    );
    // One SELECT over the model's rows; the call-level where is the statement's WHERE.
    assert!(!sql.contains(r##"AS "sub""##), "{sql}");
    assert!(sql.contains(r##"FROM "Item" WHERE "Item"."qty" > $12"##), "{sql}");
    assert!(sql.contains(r##"COUNT(*) AS "_metrics$0""##), "{sql}");
    assert!(
        sql.contains(
            r##"COUNT(*) FILTER (WHERE ("Item"."doc"#>ARRAY[$1]::text[])::jsonb::jsonb = $2) AS "_metrics$1""##
        ),
        "{sql}"
    );
    // Exact sums: numeric casts, never float8.
    assert!(
        sql.contains(r##"SUM(("Item"."doc" #>> ARRAY[$3]::text[])::numeric) AS "_metrics$2""##),
        "{sql}"
    );
    assert!(
        sql.contains(r##"SUM(("Item"."amount")::numeric) AS "_metrics$3""##),
        "{sql}"
    );
    assert!(
        sql.contains(r##"SUM((SELECT SUM(("__prisma_e"."v" #>> ARRAY[$4]::text[])::numeric) FROM jsonb_array_elements(CASE WHEN JSONB_TYPEOF(("Item"."doc"#>ARRAY[$5]::text[])::jsonb) = 'array' THEN ("Item"."doc"#>ARRAY[$6]::text[])::jsonb END) AS "__prisma_e"("v") WHERE ("__prisma_e"."v" #>> ARRAY[$7,$8]::text[]) IN ($9,$10))) AS "_metrics$4""##),
        "{sql}"
    );
    assert!(!sql.contains("float8"), "{sql}");
    // A relation condition in a metric's where is a subquery inside FILTER, not a join.
    assert!(
        sql.contains(
            r##"COUNT(*) FILTER (WHERE EXISTS(SELECT "t0"."id" FROM "Owner" AS "t0" WHERE ("t0"."name" = $11"##
        ),
        "{sql}"
    );
    assert!(!sql.contains("JOIN"), "{sql}");
}

#[test]
fn element_sum_over_the_column_itself_and_without_element_where() {
    let sql = compile(
        json!({ "metrics": [{ "elementSum": { "field": "doc", "arrayPath": [], "valuePath": [] } }] }),
        json!({ "_metrics": true }),
    )
    .unwrap();
    assert!(
        sql.contains(r##"SUM((SELECT SUM(("__prisma_e"."v" #>> ARRAY[]::text[])::numeric) FROM jsonb_array_elements(CASE WHEN JSONB_TYPEOF("Item"."doc") = 'array' THEN "Item"."doc" END) AS "__prisma_e"("v"))) AS "_metrics$0""##),
        "{sql}"
    );
}

#[test]
fn array_some_filters_rows_by_an_element_value() {
    let some = json!({ "arraySome": { "arrayPath": ["lines"], "valuePath": ["source", "item_id"], "in": ["a"] } });
    let exists = r##"EXISTS (SELECT 1 FROM jsonb_array_elements(CASE WHEN JSONB_TYPEOF(("Item"."doc"#>ARRAY[$1]::text[])::jsonb) = 'array' THEN ("Item"."doc"#>ARRAY[$2]::text[])::jsonb END) AS "__prisma_e"("v") WHERE ("__prisma_e"."v" #>> ARRAY[$3,$4]::text[]) IN ($5))"##;

    let sql = compile_on(
        "postgresql",
        "Item",
        "findMany",
        json!({ "where": { "doc": some } }),
        json!({ "id": true }),
    )
    .unwrap();
    assert!(sql.contains(exists), "{sql}");
    assert!(
        sql.contains(r##"AND JSONB_TYPEOF(("Item"."doc"#>ARRAY[$6]::text[])::jsonb) = $7"##),
        "{sql}"
    );

    // NOT: arrays without such an element (as array_element_contains).
    let sql = compile_on(
        "postgresql",
        "Item",
        "findMany",
        json!({ "where": { "NOT": { "doc": some } } }),
        json!({ "id": true }),
    )
    .unwrap();
    assert!(sql.contains(&format!("NOT ({exists} OR JSONB_TYPEOF(")), "{sql}");

    // As a metric's where and as the call-level where of an aggregate.
    let sql = compile(
        json!({ "where": { "doc": some }, "metrics": [{ "count": true, "where": { "doc": some } }] }),
        json!({ "_metrics": true }),
    )
    .unwrap();
    assert!(
        sql.contains("COUNT(*) FILTER (WHERE (EXISTS (SELECT 1 FROM jsonb_array_elements"),
        "{sql}"
    );
}

#[test]
fn array_some_refusals() {
    let find = |doc: Value| {
        compile_on(
            "postgresql",
            "Item",
            "findMany",
            json!({ "where": { "doc": doc } }),
            json!({ "id": true }),
        )
        .unwrap_err()
    };
    let err = find(json!({ "path": ["x"], "arraySome": { "arrayPath": [], "valuePath": [], "in": ["a"] } }));
    assert!(
        err.contains("`arraySome` takes its own `arrayPath` and cannot be combined with `path`."),
        "{err}"
    );
    let err = find(json!({ "arraySome": { "arrayPath": [], "valuePath": [], "in": [] } }));
    assert!(err.contains("`arraySome.in` must not be empty."), "{err}");
    let err = find(json!({ "arraySome": { "arrayPath": [], "in": ["a"] } }));
    assert!(err.contains("valuePath"), "{err}");
}

#[test]
fn metrics_refusals() {
    let count = json!([{ "count": true }]);
    let cases = [
        (json!([]), json!({}), "`metrics` must hold at least one metric."),
        (
            json!([{ "count": true, "sum": { "field": "qty" } }]),
            json!({}),
            "`metrics[0]` must hold exactly one of `count`, `sum` and `elementSum`.",
        ),
        (
            json!([{ "where": { "qty": 1 } }]),
            json!({}),
            "`metrics[0]` must hold exactly one of `count`, `sum` and `elementSum`.",
        ),
        (
            json!([{ "count": false }]),
            json!({}),
            "`metrics[0]`: `count` must be `true`.",
        ),
        (
            json!([{ "count": true }, { "sum": { "field": "doc" } }]),
            json!({}),
            "`metrics[1]`: `sum` over the Json field `doc` needs `path`.",
        ),
        (
            json!([{ "sum": { "field": "qty", "path": ["a"] } }]),
            json!({}),
            "`metrics[0]`: `path` applies to Json fields only, not to `qty`.",
        ),
        (
            json!([{ "elementSum": { "field": "doc", "arrayPath": [], "valuePath": [],
                    "elementWhere": { "valuePath": [], "in": [] } } }]),
            json!({}),
            "`metrics[0]`: `elementWhere.in` must not be empty.",
        ),
        (
            count.clone(),
            json!({ "take": 1 }),
            "`metrics` cannot be combined with `take`, `skip`, `cursor` or `orderBy`.",
        ),
        (
            count.clone(),
            json!({ "skip": 1 }),
            "`metrics` cannot be combined with `take`, `skip`, `cursor` or `orderBy`.",
        ),
        (
            count.clone(),
            json!({ "cursor": { "id": 1 } }),
            "`metrics` cannot be combined with `take`, `skip`, `cursor` or `orderBy`.",
        ),
        (
            count.clone(),
            json!({ "orderBy": [{ "id": "asc" }] }),
            "`metrics` cannot be combined with `take`, `skip`, `cursor` or `orderBy`.",
        ),
    ];
    for (metrics, extra, expected) in cases {
        let err = metric_err(metrics.clone(), extra.clone());
        assert!(err.contains(expected), "{metrics} {extra}: {err}");
    }

    // The pairing of the argument and the selection.
    let err = compile(
        json!({ "metrics": count }),
        json!({ "_count": { "selection": { "_all": true } } }),
    )
    .unwrap_err();
    assert!(err.contains("`metrics` needs the `_metrics: true` selection."), "{err}");
    let err = compile(json!({}), json!({ "_metrics": true })).unwrap_err();
    assert!(err.contains("`_metrics` needs the `metrics` argument."), "{err}");

    // Float and String fields are not offered to sum (numeric only, never float8).
    let err = metric_err(json!([{ "sum": { "field": "ratio" } }]), json!({}));
    assert!(err.contains("ItemMetricSumField"), "{err}");
}

#[test]
fn metrics_are_offered_on_postgresql_aggregate_only() {
    let metrics = json!({ "metrics": [{ "count": true }] });
    let err = compile_on(
        "postgresql",
        "Item",
        "groupBy",
        json!({ "by": ["qty"], "metrics": [{ "count": true }] }),
        json!({ "qty": true }),
    )
    .unwrap_err();
    assert!(err.contains("metrics"), "{err}");

    let err = compile_on(
        "sqlite",
        "Item",
        "aggregate",
        metrics,
        json!({ "_count": { "selection": { "_all": true } } }),
    )
    .unwrap_err();
    assert!(err.contains("metrics"), "{err}");

    let some = json!({ "where": { "doc": { "arraySome": { "arrayPath": [], "valuePath": [], "in": ["a"] } } } });
    let err = compile_on("sqlite", "Item", "findMany", some, json!({ "id": true })).unwrap_err();
    assert!(err.contains("arraySome"), "{err}");
}
