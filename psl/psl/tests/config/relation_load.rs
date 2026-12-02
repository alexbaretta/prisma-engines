//! Prisma Lossless fork (feature G): `relationLoadStrategy` and `strictRelationLoadStrategy` in the
//! client generator block.

use psl::{DefaultRelationLoadStrategy, RelationLoadSettings};

fn settings(schema: &str) -> RelationLoadSettings {
    let config = psl::parse_configuration(schema)
        .unwrap_or_else(|diag| panic!("{}", diag.to_pretty_string("schema.prisma", schema)));
    config.relation_load_settings().unwrap()
}

fn error(schema: &str) -> String {
    let message = psl::parse_configuration(schema)
        .map(drop)
        .map_err(|diag| diag.to_pretty_string("schema.prisma", schema))
        .unwrap_err();
    // Also refused by the full validation used by `prisma validate` and `generate`.
    let full = format!("{schema}\ndatasource db {{\n  provider = \"postgresql\"\n}}\n");
    assert!(psl::parse_schema_without_extensions(&full).is_err(), "{full}");
    message
}

#[test]
fn reads_the_default_strategy_and_strict_mode() {
    let schema = r#"
        generator client {
          provider                   = "prisma-client"
          previewFeatures            = ["relationJoins"]
          relationLoadStrategy       = "query"
          strictRelationLoadStrategy = true
        }
    "#;
    assert_eq!(
        settings(schema),
        RelationLoadSettings {
            default_strategy: Some(DefaultRelationLoadStrategy::Query),
            strict: true,
        }
    );

    let join = schema.replace(r#""query""#, r#""join""#).replace("= true", "= false");
    assert_eq!(
        settings(&join),
        RelationLoadSettings {
            default_strategy: Some(DefaultRelationLoadStrategy::Join),
            strict: false,
        }
    );
}

#[test]
fn not_set_is_the_default() {
    let schema = r#"
        generator client {
          provider        = "prisma-client-js"
          previewFeatures = ["relationJoins"]
        }
    "#;
    assert_eq!(settings(schema), RelationLoadSettings::default());
}

#[test]
fn the_keys_stay_in_the_generator_config() {
    let schema = r#"
        generator client {
          provider             = "prisma-client"
          previewFeatures      = ["relationJoins"]
          relationLoadStrategy = "query"
        }
    "#;
    let config = psl::parse_configuration(schema).unwrap();
    let json = psl::generators_to_json(&config.generators);
    assert!(json.contains(r#""relationLoadStrategy": "query""#), "{json}");
    assert!(!json.contains("relation_load"), "{json}");
}

#[test]
fn rejects_an_unknown_strategy() {
    let message = error(
        r#"
        generator client {
          provider             = "prisma-client"
          previewFeatures      = ["relationJoins"]
          relationLoadStrategy = "lateral"
        }
    "#,
    );
    assert!(
        message.contains(r#"`relationLoadStrategy` must be "query" or "join"."#),
        "{message}"
    );
}

#[test]
fn rejects_a_strict_value_that_is_not_a_boolean() {
    let message = error(
        r#"
        generator client {
          provider                   = "prisma-client"
          previewFeatures            = ["relationJoins"]
          strictRelationLoadStrategy = "yes"
        }
    "#,
    );
    assert!(
        message.contains("`strictRelationLoadStrategy` must be true or false."),
        "{message}"
    );
}

#[test]
fn requires_the_relation_joins_preview_feature() {
    let message = error(
        r#"
        generator client {
          provider             = "prisma-client"
          relationLoadStrategy = "query"
        }
    "#,
    );
    assert!(
        message.contains(r#"`relationLoadStrategy` requires the "relationJoins" preview feature"#),
        "{message}"
    );

    let message = error(
        r#"
        generator client {
          provider                   = "prisma-client-js"
          strictRelationLoadStrategy = true
        }
    "#,
    );
    assert!(
        message.contains(r#"`strictRelationLoadStrategy` requires the "relationJoins" preview feature"#),
        "{message}"
    );
}

#[test]
fn client_generators_must_agree() {
    let message = error(
        r#"
        generator a {
          provider             = "prisma-client"
          previewFeatures      = ["relationJoins"]
          relationLoadStrategy = "query"
        }

        generator b {
          provider             = "prisma-client-js"
          previewFeatures      = ["relationJoins"]
          relationLoadStrategy = "join"
        }
    "#,
    );
    assert!(
        message.contains("The client generators `a` and `b` set different"),
        "{message}"
    );

    let agreeing = r#"
        generator a {
          provider             = "prisma-client"
          previewFeatures      = ["relationJoins"]
          relationLoadStrategy = "query"
        }

        generator b {
          provider             = "prisma-client-js"
          previewFeatures      = ["relationJoins"]
          relationLoadStrategy = "query"
        }

        generator docs {
          provider = "prisma-docs-generator"
        }
    "#;
    assert_eq!(
        settings(agreeing).default_strategy,
        Some(DefaultRelationLoadStrategy::Query)
    );
}

#[test]
fn other_generators_keep_their_keys_unvalidated() {
    let schema = r#"
        generator other {
          provider                   = "some-other-generator"
          relationLoadStrategy       = "anything"
          strictRelationLoadStrategy = "maybe"
        }
    "#;
    assert_eq!(settings(schema), RelationLoadSettings::default());
}
