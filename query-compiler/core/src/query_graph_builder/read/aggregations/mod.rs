mod aggregate;
mod group_by;
mod metrics;

pub(crate) use aggregate::*;
pub(crate) use group_by::*;

use super::*;
use crate::FieldPair;
use itertools::Itertools;
use query_structure::{AggregationSelection, Model, ScalarFieldRef};
use schema::constants::aggregations::*;

/// Resolves the given field as a aggregation query.
fn resolve_query(
    field: FieldPair<'_>,
    model: &Model,
    allow_deprecated: bool,
) -> QueryGraphBuilderResult<AggregationSelection> {
    let count_resolver = |mut field: FieldPair<'_>, model: &Model| {
        let nested_fields = field
            .parsed_field
            .nested_fields
            .as_mut()
            .expect("Expected at least one selection for aggregate");

        let all_position = nested_fields
            .fields
            .iter()
            .find_position(|f| f.parsed_field.name == "_all");

        match all_position {
            Some((pos, _)) => {
                nested_fields.fields.remove(pos);

                AggregationSelection::Count {
                    all: Some(model.into()),
                    fields: resolve_fields(model, field),
                }
            }
            None => AggregationSelection::Count {
                all: None,
                fields: resolve_fields(model, field),
            },
        }
    };

    let query = match field.parsed_field.name.as_str() {
        COUNT if allow_deprecated => count_resolver(field, model),
        AVG if allow_deprecated => AggregationSelection::Average(resolve_fields(model, field)),
        SUM if allow_deprecated => AggregationSelection::Sum(resolve_fields(model, field)),
        MIN if allow_deprecated => AggregationSelection::Min(resolve_fields(model, field)),
        MAX if allow_deprecated => AggregationSelection::Max(resolve_fields(model, field)),

        UNDERSCORE_COUNT => count_resolver(field, model),
        UNDERSCORE_AVG => AggregationSelection::Average(resolve_fields(model, field)),
        UNDERSCORE_SUM => AggregationSelection::Sum(resolve_fields(model, field)),
        UNDERSCORE_MIN => AggregationSelection::Min(resolve_fields(model, field)),
        UNDERSCORE_MAX => AggregationSelection::Max(resolve_fields(model, field)),
        // Prisma Lossless fork (H-4); `elementPath` is applied by `apply_element_paths`.
        UNDERSCORE_ELEMENT_COUNT => AggregationSelection::ElementCount(resolve_fields(model, field)),
        UNDERSCORE_ELEMENT_SUM => {
            let fields = resolve_fields(model, field);
            let element_paths = vec![Vec::new(); fields.len()];
            AggregationSelection::ElementSum { fields, element_paths }
        }
        // Prisma Lossless fork (H-12 P1); filled from `metrics` by `metrics::apply_metrics`.
        UNDERSCORE_METRICS => AggregationSelection::Metrics {
            metrics: Vec::new(),
            dm: model.dm.clone(),
        },

        name => AggregationSelection::Field(model.fields().find_from_scalar(name).unwrap()),
    };

    Ok(query)
}

fn resolve_fields(model: &Model, field: FieldPair<'_>) -> Vec<ScalarFieldRef> {
    let scalars = model.fields().scalar();
    let fields = field
        .parsed_field
        .nested_fields
        .expect("Expected at least one selection for aggregate")
        .fields;

    fields
        .into_iter()
        .filter_map(|f| {
            if f.parsed_field.name == "_all" {
                None
            } else {
                scalars.clone().find_map(|sf| {
                    if sf.name() == f.parsed_field.name {
                        Some(sf)
                    } else {
                        None
                    }
                })
            }
        })
        .collect()
}

fn collect_selection_tree(fields: &[FieldPair<'_>]) -> Vec<(String, Option<Vec<String>>)> {
    fields
        .iter()
        .map(|field| {
            let field = &field.parsed_field;
            (
                field.name.clone(),
                field.nested_fields.as_ref().and_then(|nested_object| {
                    let nested: Vec<_> = nested_object
                        .fields
                        .iter()
                        .map(|f| f.parsed_field.name.clone())
                        .collect();

                    if nested.is_empty() { None } else { Some(nested) }
                }),
            )
        })
        .collect()
}

/// Prisma Lossless fork (H-4): applies the `elementPath` argument, `{ <Json field>: [String] }`, to the
/// `_elementSum` selection. A path for a field `_elementSum` does not select is refused (it would be
/// ignored).
fn apply_element_paths(
    selectors: &mut [AggregationSelection],
    element_path: Option<crate::ParsedInputValue<'_>>,
) -> QueryGraphBuilderResult<()> {
    let Some(element_path) = element_path else {
        return Ok(());
    };
    let map: crate::ParsedInputMap<'_> = element_path.try_into()?;

    for (name, value) in map {
        let path = match value.try_into()? {
            query_structure::PrismaValue::List(items) => items
                .into_iter()
                .map(|item| match item {
                    query_structure::PrismaValue::String(segment) => Ok(segment),
                    _ => Err(QueryGraphBuilderError::InputError(format!(
                        "`elementPath`: the path of `{name}` must be a list of strings."
                    ))),
                })
                .collect::<QueryGraphBuilderResult<Vec<_>>>()?,
            _ => {
                return Err(QueryGraphBuilderError::InputError(format!(
                    "`elementPath`: the path of `{name}` must be a list of strings."
                )));
            }
        };

        let slot = selectors.iter_mut().find_map(|selection| match selection {
            AggregationSelection::ElementSum { fields, element_paths } => fields
                .iter()
                .position(|field| field.name() == name)
                .map(|position| &mut element_paths[position]),
            _ => None,
        });

        match slot {
            Some(slot) => *slot = path,
            None => {
                return Err(QueryGraphBuilderError::InputError(format!(
                    "`elementPath` names `{name}`, which `_elementSum` does not select."
                )));
            }
        }
    }

    Ok(())
}
