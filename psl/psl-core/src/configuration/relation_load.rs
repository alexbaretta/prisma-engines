//! Prisma Lossless fork (feature G): the client's relation load settings, set in the client
//! generator block:
//!
//! ```prisma
//! generator client {
//!   provider                   = "prisma-client"
//!   previewFeatures            = ["relationJoins"]
//!   relationLoadStrategy       = "query"
//!   strictRelationLoadStrategy = true
//! }
//! ```
//!
//! `relationLoadStrategy` is the strategy of a query that does not choose one; with
//! `strictRelationLoadStrategy`, a query that explicitly asks for `join` must run as one SQL
//! statement without an in-memory step, or fail. The keys are validated here, for client
//! generators only, and stay in the generator's `config` (the schema engine ignores generator
//! keys).

use crate::{PreviewFeature, ast, diagnostics::DatamodelError};
use enumflags2::BitFlags;
use parser_database::ast::Expression;

pub(crate) const RELATION_LOAD_STRATEGY_KEY: &str = "relationLoadStrategy";
pub(crate) const STRICT_RELATION_LOAD_STRATEGY_KEY: &str = "strictRelationLoadStrategy";

/// The generator providers whose blocks configure the generated client.
const CLIENT_PROVIDERS: [&str; 3] = ["prisma-client", "prisma-client-js", "prisma-client-ts"];

/// The default relation load strategy a client generator sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultRelationLoadStrategy {
    Query,
    Join,
}

/// A client's relation load settings; the default value means "not set".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RelationLoadSettings {
    /// The strategy of a query that does not choose one.
    pub default_strategy: Option<DefaultRelationLoadStrategy>,
    /// Whether an explicit `join` must run as one SQL statement without an in-memory step.
    pub strict: bool,
}

pub(crate) fn is_client_provider(provider: Option<&str>) -> bool {
    provider.is_some_and(|provider| CLIENT_PROVIDERS.contains(&provider))
}

/// Reads and validates the settings of one client generator block.
pub(crate) fn parse_relation_load_settings(
    strategy: Option<&Expression>,
    strict: Option<&Expression>,
    preview_features: BitFlags<PreviewFeature>,
    generator_span: ast::Span,
    errors: &mut Vec<DatamodelError>,
) -> RelationLoadSettings {
    let default_strategy = strategy.and_then(|expr| match expr {
        Expression::StringValue(value, _) if value == "query" => Some(DefaultRelationLoadStrategy::Query),
        Expression::StringValue(value, _) if value == "join" => Some(DefaultRelationLoadStrategy::Join),
        _ => {
            errors.push(DatamodelError::new_validation_error(
                &format!(r#"`{RELATION_LOAD_STRATEGY_KEY}` must be "query" or "join"."#),
                expr.span(),
            ));
            None
        }
    });

    let strict = strict.is_some_and(|expr| match expr {
        Expression::ConstantValue(value, _) if value == "true" => true,
        Expression::ConstantValue(value, _) if value == "false" => false,
        _ => {
            errors.push(DatamodelError::new_validation_error(
                &format!("`{STRICT_RELATION_LOAD_STRATEGY_KEY}` must be true or false."),
                expr.span(),
            ));
            false
        }
    });

    if (strategy.is_some() || strict) && !preview_features.contains(PreviewFeature::RelationJoins) {
        let key = if strategy.is_some() {
            RELATION_LOAD_STRATEGY_KEY
        } else {
            STRICT_RELATION_LOAD_STRATEGY_KEY
        };
        errors.push(DatamodelError::new_validation_error(
            &format!(r#"`{key}` requires the "relationJoins" preview feature in the same generator block."#),
            generator_span,
        ));
    }

    RelationLoadSettings {
        default_strategy,
        strict,
    }
}
