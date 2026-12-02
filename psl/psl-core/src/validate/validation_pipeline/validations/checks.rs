//! Prisma Lossless fork (H-1): `@@check` constraints.

use crate::{diagnostics::DatamodelError, validate::validation_pipeline::context::Context};
use parser_database::walkers::ModelWalker;
use std::collections::HashSet;

/// `@@check` is a PostgreSQL table constraint: refused on other connectors and on views, and its
/// names are unique within the model.
pub(super) fn validate(model: ModelWalker<'_>, ctx: &mut Context<'_>) {
    let mut names = HashSet::new();

    for check in model.checks() {
        let span = check.ast_attribute().span;

        if model.ast_model().is_view() {
            ctx.push_error(DatamodelError::new_attribute_validation_error(
                "@@check is not supported on views: a view has no table constraints.",
                "@@check",
                span,
            ));
            continue;
        }

        if !ctx.connector.is_postgres() {
            ctx.push_error(DatamodelError::new_attribute_validation_error(
                &format!(
                    "@@check is supported only on PostgreSQL, not on {}.",
                    connector_label(ctx)
                ),
                "@@check",
                span,
            ));
            continue;
        }

        if let Some(name) = check.mapped_name()
            && !names.insert(name)
        {
            ctx.push_error(DatamodelError::new_attribute_validation_error(
                &format!("The check constraint name `{name}` is used more than once on the model."),
                "@@check",
                span,
            ));
        }
    }
}

/// The connector, as named in a "supported only on PostgreSQL" error: the empty connector of a
/// schema without a datasource has only a Rust type name.
pub(super) fn connector_label(ctx: &Context<'_>) -> String {
    if ctx.connector.provider_name() == "empty" {
        "a schema without a datasource".to_owned()
    } else {
        ctx.connector.name().to_owned()
    }
}
