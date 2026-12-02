//! Prisma Lossless fork (feature G): the client generator's `relationLoadStrategy` default and
//! `strictRelationLoadStrategy`.

use quaint::{
    prelude::{ConnectionInfo, ExternalConnectionInfo, SqlFamily},
    visitor::Postgres,
};
use query_core::{QueryDocument, QueryGraphBuilder};
use query_structure::psl;
use request_handlers::{JsonBody, JsonSingleQuery, RequestBody};
use serde_json::{Value, json};
use sql_query_builder::{Context, SqlQueryBuilder};
use std::sync::Arc;

const MODELS: &str = r#"
datasource db {
  provider = "postgresql"
}

model Author {
  id    Int    @id
  name  String
  posts Post[]
}

model Post {
  id       Int       @id
  title    String
  meta     Json?     @db.Json
  authorId Int
  author   Author    @relation(fields: [authorId], references: [id])
  comments Comment[]
  tags     Tag[]
}

model Comment {
  id     Int     @id
  body   String
  postId Int
  post   Post    @relation(fields: [postId], references: [id])
  votes  Vote[]
}

model Vote {
  id        Int     @id
  up        Boolean
  commentId Int
  comment   Comment @relation(fields: [commentId], references: [id])
}

model Tag {
  id    Int    @id
  name  String
  posts Post[]
}
"#;

/// A schema whose client generator sets `settings` (generator block lines).
fn schema(settings: &str) -> String {
    format!(
        "generator client {{\n  provider        = \"prisma-client\"\n  previewFeatures = [\"relationJoins\"]\n{settings}\n}}\n{MODELS}"
    )
}

/// Compiles `query`; `Err` carries the query-building error.
fn compile(schema: &str, query: Value) -> Result<String, String> {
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
        .map_err(|err| err.to_string())?;

    let connection_info = ConnectionInfo::External(ExternalConnectionInfo::new(SqlFamily::Postgres, None, None, true));
    let ctx = Context::new(&connection_info, None);
    let expr =
        query_compiler::translate(graph, &SqlQueryBuilder::<Postgres<'_>>::new(ctx)).map_err(|err| err.to_string())?;
    Ok(expr.pretty_print(false, 80).unwrap())
}

/// The number of SQL statements in a compiled plan.
fn statements(plan: &str) -> usize {
    plan.matches("query «").count() + plan.matches("execute «").count()
}

/// `findUnique` of an author with posts, their comments and the comments' votes (four levels),
/// with `extra` merged into the arguments.
fn deep_author(extra: Value) -> Value {
    let mut arguments = json!({ "where": { "id": 1 } });
    arguments
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    json!({
        "modelName": "Author",
        "action": "findUnique",
        "query": {
            "arguments": arguments,
            "selection": {
                "$scalars": true,
                "posts": { "selection": { "$scalars": true, "comments": {
                    "selection": { "$scalars": true, "votes": { "selection": { "$scalars": true } } }
                } } }
            }
        }
    })
}

#[test]
fn a_query_default_keeps_unspecified_queries_on_the_query_strategy() {
    let schema = schema(r#"  relationLoadStrategy = "query""#);

    let plan = compile(&schema, deep_author(json!({}))).unwrap();
    assert_eq!(statements(&plan), 4, "{plan}");
    assert!(!plan.contains("LATERAL"), "{plan}");

    let plan = compile(&schema, deep_author(json!({ "relationLoadStrategy": "join" }))).unwrap();
    assert_eq!(statements(&plan), 1, "{plan}");
    assert!(plan.contains("LATERAL"), "{plan}");
}

#[test]
fn without_the_setting_the_default_is_unchanged() {
    let plan = compile(&schema(""), deep_author(json!({}))).unwrap();
    assert_eq!(statements(&plan), 1, "{plan}");

    let plan = compile(&schema(r#"  relationLoadStrategy = "join""#), deep_author(json!({}))).unwrap();
    assert_eq!(statements(&plan), 1, "{plan}");

    let plan = compile(
        &schema(r#"  relationLoadStrategy = "join""#),
        deep_author(json!({ "relationLoadStrategy": "query" })),
    )
    .unwrap();
    assert_eq!(statements(&plan), 4, "{plan}");
}
