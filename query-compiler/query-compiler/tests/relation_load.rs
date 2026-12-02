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

fn strict() -> String {
    schema("  relationLoadStrategy       = \"query\"\n  strictRelationLoadStrategy = true")
}

fn find_many(model: &str, arguments: Value, selection: Value) -> Value {
    json!({ "modelName": model, "action": "findMany", "query": { "arguments": arguments, "selection": selection } })
}

#[track_caller]
fn assert_refused(result: Result<String, String>, expected: &str) {
    match result {
        Ok(plan) => panic!("expected an error containing {expected:?}, got a plan:\n{plan}"),
        Err(err) => {
            assert!(err.contains(expected), "expected {expected:?} in: {err}");
            assert!(err.contains("cannot run as one SQL statement"), "{err}");
        }
    }
}

#[test]
fn strict_join_is_one_statement_when_possible() {
    let plan = compile(&strict(), deep_author(json!({ "relationLoadStrategy": "join" }))).unwrap();
    assert_eq!(statements(&plan), 1, "{plan}");
    assert!(!plan.contains("process"), "{plan}");

    // The reversal for a negative take is allowed.
    let plan = compile(
        &strict(),
        find_many(
            "Author",
            json!({ "relationLoadStrategy": "join", "take": -2 }),
            json!({ "$scalars": true, "posts": { "selection": { "$scalars": true } } }),
        ),
    )
    .unwrap();
    assert_eq!(statements(&plan), 1, "{plan}");

    // A distinct whose orderBy starts with the distinct fields is a native DISTINCT ON.
    let plan = compile(
        &strict(),
        find_many(
            "Author",
            json!({ "relationLoadStrategy": "join" }),
            json!({ "$scalars": true, "posts": {
                "arguments": { "distinct": ["title"], "orderBy": [{ "title": "asc" }] },
                "selection": { "$scalars": true }
            } }),
        ),
    )
    .unwrap();
    assert_eq!(statements(&plan), 1, "{plan}");
}

#[test]
fn strict_join_refuses_a_cursor() {
    assert_refused(
        compile(
            &strict(),
            find_many(
                "Author",
                json!({ "relationLoadStrategy": "join", "cursor": { "id": 1 }, "take": 2 }),
                json!({ "$scalars": true, "posts": { "selection": { "$scalars": true } } }),
            ),
        ),
        "a `cursor` on the query needs the `query` strategy",
    );

    assert_refused(
        compile(
            &strict(),
            deep_author(json!({ "relationLoadStrategy": "join" }))
                .pointer("/query")
                .map(|_| {
                    json!({
                        "modelName": "Author",
                        "action": "findUnique",
                        "query": {
                            "arguments": { "where": { "id": 1 }, "relationLoadStrategy": "join" },
                            "selection": { "posts": { "selection": { "comments": {
                                "arguments": { "cursor": { "id": 3 }, "take": 2 },
                                "selection": { "$scalars": true }
                            } } } }
                        }
                    })
                })
                .unwrap(),
        ),
        "a `cursor` on `posts.comments` needs the `query` strategy",
    );
}

#[test]
fn strict_join_refuses_an_in_memory_distinct() {
    let posts = |posts: Value| json!({ "$scalars": true, "posts": posts });

    assert_refused(
        compile(
            &strict(),
            find_many(
                "Author",
                json!({ "relationLoadStrategy": "join" }),
                posts(json!({
                    "arguments": { "distinct": ["title"], "orderBy": [{ "id": "asc" }] },
                    "selection": { "$scalars": true }
                })),
            ),
        ),
        "the `distinct` on `posts` cannot be a `DISTINCT ON` (`orderBy` does not start with the `distinct` fields)",
    );

    assert_refused(
        compile(
            &strict(),
            find_many(
                "Post",
                json!({ "relationLoadStrategy": "join", "distinct": ["meta"] }),
                json!({ "$scalars": true }),
            ),
        ),
        "a `@db.Json` or `@db.Xml` field cannot be compared in SQL",
    );

    assert_refused(
        compile(
            &strict(),
            find_many(
                "Post",
                json!({ "relationLoadStrategy": "join" }),
                json!({ "$scalars": true, "tags": {
                    "arguments": { "distinct": ["name"], "orderBy": [{ "id": "asc" }] },
                    "selection": { "$scalars": true }
                } }),
            ),
        ),
        "the `distinct` on `tags` cannot be a `DISTINCT ON` (a many-to-many relation is never de-duplicated in SQL)",
    );
}

#[test]
fn strict_join_covers_the_read_back_of_a_write() {
    assert_refused(
        compile(
            &strict(),
            json!({
                "modelName": "Author",
                "action": "createOne",
                "query": {
                    "arguments": { "data": { "id": 9, "name": "a" }, "relationLoadStrategy": "join" },
                    "selection": { "$scalars": true, "posts": {
                        "arguments": { "cursor": { "id": 1 } },
                        "selection": { "$scalars": true }
                    } }
                }
            }),
        ),
        "a `cursor` on `posts` needs the `query` strategy",
    );
}

#[test]
fn without_strict_mode_or_an_explicit_join_the_query_falls_back() {
    let cursor_query = |strategy: Option<&str>| {
        let mut arguments = json!({ "cursor": { "id": 1 }, "take": 2 });
        if let Some(strategy) = strategy {
            arguments["relationLoadStrategy"] = json!(strategy);
        }
        find_many(
            "Author",
            arguments,
            json!({ "$scalars": true, "posts": { "selection": { "$scalars": true } } }),
        )
    };

    // Not strict: an explicit join with a cursor falls back to the query strategy, as in stock Prisma.
    let plan = compile(
        &schema(r#"  relationLoadStrategy = "query""#),
        cursor_query(Some("join")),
    )
    .unwrap();
    assert_eq!(statements(&plan), 2, "{plan}");

    // Strict, but no explicit join: the default applies and nothing is refused.
    let plan = compile(&strict(), cursor_query(None)).unwrap();
    assert_eq!(statements(&plan), 2, "{plan}");
}

/// A `distinct` on a `@db.Json` field without `orderBy` is not a `DISTINCT ON` under the join strategy:
/// PostgreSQL cannot compare `json` ("could not identify an equality operator for type json").
#[test]
fn a_json_distinct_is_never_a_distinct_on() {
    let plan = compile(
        &schema(""),
        find_many(
            "Post",
            json!({ "relationLoadStrategy": "join", "distinct": ["meta"] }),
            json!({ "$scalars": true }),
        ),
    )
    .unwrap();
    assert!(!plan.contains("DISTINCT ON"), "{plan}");
    assert!(plan.contains("distinct: (meta)"), "{plan}");
}
