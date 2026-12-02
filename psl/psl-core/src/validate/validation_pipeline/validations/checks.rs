//! Prisma Lossless fork (H-1): `@@check` constraints.

use crate::{
    datamodel_connector::Flavour, diagnostics::DatamodelError, validate::validation_pipeline::context::Context,
};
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

        if ctx.connector.flavour() != Flavour::Postgres {
            ctx.push_error(DatamodelError::new_attribute_validation_error(
                &format!(
                    "@@check is supported only on PostgreSQL, not on {}.",
                    ctx.connector.name()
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
