//! Prisma Lossless fork (H-12 P1): the `metrics` argument of aggregate and its `_metrics` selection.

use super::*;
use crate::{ParsedInputMap, ParsedInputValue, query_graph_builder::extractors::extract_filter};
use query_structure::{Metric, MetricElementMatch, MetricKind, PrismaValue, QueryArguments, Take, TypeIdentifier};
use schema::constants::metrics;

/// Fills the `_metrics` selection from the `metrics` argument. Refused: one without the other, an
/// empty `metrics`, and `metrics` with `take`, `skip`, `cursor` or `orderBy` (the metrics are computed
/// in the one `SELECT` of the aggregate, over the rows of its `where`).
pub(super) fn apply_metrics(
    selectors: &mut [AggregationSelection],
    metrics_arg: Option<ParsedInputValue<'_>>,
    query_args: &QueryArguments,
    model: &Model,
) -> QueryGraphBuilderResult<()> {
    let selection = selectors.iter_mut().find_map(|selection| match selection {
        AggregationSelection::Metrics { metrics, .. } => Some(metrics),
        _ => None,
    });

    let (selection, metrics_arg) = match (selection, metrics_arg) {
        (None, None) => return Ok(()),
        (Some(selection), Some(metrics_arg)) => (selection, metrics_arg),
        (Some(_), None) => return Err(input_error("`_metrics` needs the `metrics` argument.")),
        (None, Some(_)) => return Err(input_error("`metrics` needs the `_metrics: true` selection.")),
    };

    let paginated = query_args.take != Take::All || query_args.skip.is_some() || query_args.cursor.is_some();
    if paginated || !query_args.order_by.is_empty() {
        return Err(input_error(
            "`metrics` cannot be combined with `take`, `skip`, `cursor` or `orderBy`.",
        ));
    }

    let entries: Vec<ParsedInputValue<'_>> = metrics_arg.try_into()?;
    if entries.is_empty() {
        return Err(input_error("`metrics` must hold at least one metric."));
    }

    *selection = entries
        .into_iter()
        .enumerate()
        .map(|(position, entry)| parse_metric(position, entry.try_into()?, model))
        .collect::<QueryGraphBuilderResult<_>>()?;

    Ok(())
}

fn parse_metric(position: usize, mut entry: ParsedInputMap<'_>, model: &Model) -> QueryGraphBuilderResult<Metric> {
    let at = format!("`metrics[{position}]`");

    let filter = match entry.swap_remove(metrics::WHERE) {
        Some(value) => {
            let filter_map: Option<ParsedInputMap<'_>> = value.try_into()?;
            filter_map.map(|map| extract_filter(map, model)).transpose()?
        }
        None => None,
    };

    let mut kinds = entry.into_iter();
    let (Some((name, value)), None) = (kinds.next(), kinds.next()) else {
        return Err(input_error(format!(
            "{at} must hold exactly one of `count`, `sum` and `elementSum`."
        )));
    };

    let kind = match name.as_ref() {
        metrics::COUNT => match PrismaValue::try_from(value)? {
            PrismaValue::Boolean(true) => MetricKind::Count,
            _ => return Err(input_error(format!("{at}: `count` must be `true`."))),
        },
        metrics::SUM => parse_sum(&at, value.try_into()?, model)?,
        metrics::ELEMENT_SUM => parse_element_sum(&at, value.try_into()?, model)?,
        other => unreachable!("the query schema offers no metric `{other}`"),
    };

    Ok(Metric {
        position: position.to_string(),
        kind,
        filter,
    })
}

/// `sum: { field, path? }`: a `Json` field needs `path`; an `Int`, `BigInt` or `Decimal` field takes
/// none.
fn parse_sum(at: &str, mut sum: ParsedInputMap<'_>, model: &Model) -> QueryGraphBuilderResult<MetricKind> {
    let field = metric_field(at, &mut sum, model)?;
    let json_path = sum
        .swap_remove(metrics::PATH)
        .map(|path| string_list(at, metrics::PATH, path))
        .transpose()?;

    match (field.type_identifier(), &json_path) {
        (TypeIdentifier::Json, Some(_)) => {}
        (TypeIdentifier::Json, None) => {
            return Err(input_error(format!(
                "{at}: `sum` over the Json field `{}` needs `path`.",
                field.name()
            )));
        }
        (TypeIdentifier::Int | TypeIdentifier::BigInt | TypeIdentifier::Decimal, None) => {}
        (TypeIdentifier::Int | TypeIdentifier::BigInt | TypeIdentifier::Decimal, Some(_)) => {
            return Err(input_error(format!(
                "{at}: `path` applies to Json fields only, not to `{}`.",
                field.name()
            )));
        }
        _ => unreachable!("the query schema offers sum fields of type Int, BigInt, Decimal and Json only"),
    }

    Ok(MetricKind::Sum { field, json_path })
}

/// `elementSum: { field, arrayPath, valuePath, elementWhere?: { valuePath, in } }`.
fn parse_element_sum(
    at: &str,
    mut element_sum: ParsedInputMap<'_>,
    model: &Model,
) -> QueryGraphBuilderResult<MetricKind> {
    let field = metric_field(at, &mut element_sum, model)?;
    let array_path = required_string_list(at, &mut element_sum, metrics::ARRAY_PATH)?;
    let value_path = required_string_list(at, &mut element_sum, metrics::VALUE_PATH)?;

    let element_match = match element_sum.swap_remove(metrics::ELEMENT_WHERE) {
        Some(value) => {
            let mut element_where: ParsedInputMap<'_> = value.try_into()?;
            let value_path = required_string_list(at, &mut element_where, metrics::VALUE_PATH)?;
            let values = required_string_list(at, &mut element_where, metrics::IN)?;
            if values.is_empty() {
                return Err(input_error(format!("{at}: `elementWhere.in` must not be empty.")));
            }
            Some(MetricElementMatch { value_path, values })
        }
        None => None,
    };

    Ok(MetricKind::ElementSum {
        field,
        array_path,
        value_path,
        element_match,
    })
}

fn metric_field(at: &str, map: &mut ParsedInputMap<'_>, model: &Model) -> QueryGraphBuilderResult<ScalarFieldRef> {
    let name = match map.swap_remove(metrics::FIELD).map(PrismaValue::try_from).transpose()? {
        Some(PrismaValue::Enum(name) | PrismaValue::String(name)) => name,
        _ => unreachable!("the query schema requires `field` as a field name"),
    };
    model
        .fields()
        .find_from_scalar(&name)
        .map_err(|_| input_error(format!("{at}: `{name}` is not a field of `{}`.", model.name())))
}

fn required_string_list(at: &str, map: &mut ParsedInputMap<'_>, key: &str) -> QueryGraphBuilderResult<Vec<String>> {
    match map.swap_remove(key) {
        Some(value) => string_list(at, key, value),
        None => unreachable!("the query schema requires `{key}`"),
    }
}

fn string_list(at: &str, key: &str, value: ParsedInputValue<'_>) -> QueryGraphBuilderResult<Vec<String>> {
    match PrismaValue::try_from(value)? {
        PrismaValue::List(items) => items
            .into_iter()
            .map(|item| match item {
                PrismaValue::String(segment) => Ok(segment),
                _ => Err(input_error(format!("{at}: `{key}` must be a list of strings."))),
            })
            .collect(),
        _ => Err(input_error(format!("{at}: `{key}` must be a list of strings."))),
    }
}

fn input_error(message: impl Into<String>) -> QueryGraphBuilderError {
    QueryGraphBuilderError::InputError(message.into())
}
