use super::*;
use crate::{AggregateRecordsQuery, ArgumentListLookup, ParsedInputValue, ReadQuery, query_document::ParsedField};
use query_structure::{
    DateTruncUnit, Filter, GroupByTransform, Model, OrderBy, PrismaValue, ScalarFieldRef, TypeIdentifier,
};
use schema::constants::args;
use std::convert::TryInto;

pub(crate) fn group_by(mut field: ParsedField<'_>, model: Model) -> QueryGraphBuilderResult<ReadQuery> {
    let name = field.name;
    let alias = field.alias;
    let model = model;

    let by_arg = field.arguments.lookup(args::BY).unwrap().value;
    let group_by = extract_grouping(by_arg)?;
    let having: Option<Filter> = match field.arguments.lookup(args::HAVING) {
        Some(having_arg) => Some(extract_filter(having_arg.value.try_into()?, &model)?),
        None => None,
    };
    let mut group_keys = match field.arguments.lookup(args::TRUNCATE) {
        Some(truncate_arg) => extract_truncation(truncate_arg.value, &model)?,
        None => vec![],
    };
    if let Some(unnest_arg) = field.arguments.lookup(args::UNNEST) {
        group_keys.extend(extract_unnest(unnest_arg.value, &model)?);
    }
    let element_path = field.arguments.lookup(args::ELEMENT_PATH).map(|arg| arg.value);

    let args = extractors::extract_query_args(field.arguments, &model)?;
    let nested_fields = field.nested_fields.unwrap().fields;
    let selection_order = collect_selection_tree(&nested_fields);

    let mut selectors: Vec<_> = nested_fields
        .into_iter()
        .map(|field| resolve_query(field, &model, false))
        .collect::<QueryGraphBuilderResult<_>>()?;
    apply_element_paths(&mut selectors, element_path)?;

    verify_selections(&selectors, &group_by)
        .and_then(|_| verify_orderings(&args.order_by, &group_by))
        .and_then(|_| verify_having(having.as_ref(), &selectors))
        .and_then(|_| verify_group_keys(&group_keys, &group_by, having.as_ref()))?;

    Ok(ReadQuery::AggregateRecordsQuery(AggregateRecordsQuery {
        name,
        alias,
        model,
        selection_order,
        args,
        selectors,
        group_by,
        having,
        group_keys,
    }))
}

/// Prisma Lossless fork (H-3): the `truncate` argument, `{ <DateTime field>: <unit> }`.
fn extract_truncation(
    value: ParsedInputValue<'_>,
    model: &Model,
) -> QueryGraphBuilderResult<Vec<(ScalarFieldRef, GroupByTransform)>> {
    let map: crate::ParsedInputMap<'_> = value.try_into()?;
    map.into_iter()
        .map(|(name, value)| {
            let field = model.fields().find_from_scalar(&name).map_err(|_| {
                QueryGraphBuilderError::InputError(format!("`truncate`: `{name}` is not a field of the model"))
            })?;
            let unit = match value.try_into()? {
                PrismaValue::Enum(unit) | PrismaValue::String(unit) => DateTruncUnit::parse(&unit),
                _ => None,
            }
            .ok_or_else(|| QueryGraphBuilderError::InputError(format!("`truncate`: invalid unit for `{name}`")))?;
            Ok((field, GroupByTransform::Truncate(unit)))
        })
        .collect()
}

/// Prisma Lossless fork (H-7): the `unnest` argument, `{ <Json field>: true }`. At most one field
/// (each unnested field multiplies the rows).
fn extract_unnest(
    value: ParsedInputValue<'_>,
    model: &Model,
) -> QueryGraphBuilderResult<Vec<(ScalarFieldRef, GroupByTransform)>> {
    let map: crate::ParsedInputMap<'_> = value.try_into()?;
    let mut fields = Vec::new();
    for (name, value) in map {
        let field = model.fields().find_from_scalar(&name).map_err(|_| {
            QueryGraphBuilderError::InputError(format!("`unnest`: `{name}` is not a field of the model"))
        })?;
        if field.type_identifier() != TypeIdentifier::Json || field.is_list() {
            return Err(QueryGraphBuilderError::InputError(format!(
                "`unnest`: `{name}` is not a Json field."
            )));
        }
        if matches!(value.try_into()?, PrismaValue::Boolean(true)) {
            fields.push((field, GroupByTransform::Unnest));
        }
    }
    if fields.len() > 1 {
        return Err(QueryGraphBuilderError::InputError(
            "`unnest` takes at most one field.".to_owned(),
        ));
    }
    Ok(fields)
}

/// Prisma Lossless fork (H-3, H-7): every transformed (truncated or unnested) field is grouped by,
/// and `having` does not filter one (it would compare the raw column, which is not grouped).
fn verify_group_keys(
    group_keys: &[(ScalarFieldRef, GroupByTransform)],
    group_by: &[ScalarFieldRef],
    having: Option<&Filter>,
) -> QueryGraphBuilderResult<()> {
    let argument = |transform: &GroupByTransform| match transform {
        GroupByTransform::Truncate(_) => ("truncate", "truncated"),
        GroupByTransform::Unnest => ("unnest", "unnested"),
    };
    if let Some((field, transform)) = group_keys.iter().find(|(field, _)| !group_by.contains(field)) {
        return Err(QueryGraphBuilderError::InputError(format!(
            "`{}` names `{}`, which is not in the by-arguments of the query.",
            argument(transform).0,
            field.name()
        )));
    }
    let filtered = having.map(plain_scalar_fields).unwrap_or_default();
    if let Some((field, transform)) = group_keys.iter().find(|(field, _)| filtered.contains(&field)) {
        return Err(QueryGraphBuilderError::InputError(format!(
            "`having` cannot filter `{}`, which is {}; filter it in `where` instead.",
            field.name(),
            argument(transform).1
        )));
    }
    Ok(())
}

/// The scalar fields a filter compares directly (not inside aggregation filters).
fn plain_scalar_fields(filter: &Filter) -> Vec<&ScalarFieldRef> {
    match filter {
        Filter::And(inner) | Filter::Or(inner) | Filter::Not(inner) => {
            inner.iter().flat_map(plain_scalar_fields).collect()
        }
        Filter::Scalar(sf) => sf.scalar_fields(),
        _ => vec![],
    }
}

/// Cross checks that the selections of the request are valid with regard to the requested group bys:
/// Every plain scalar field in the selectors must be present in the group by as well.
fn verify_selections(selectors: &[AggregationSelection], group_by: &[ScalarFieldRef]) -> QueryGraphBuilderResult<()> {
    let mut missing_fields = vec![];

    for selector in selectors {
        if let AggregationSelection::Field(field) = selector
            && !group_by.contains(field)
        {
            missing_fields.push(field.name().to_owned());
        }
    }

    if missing_fields.is_empty() {
        Ok(())
    } else {
        Err(QueryGraphBuilderError::InputError(format!(
            "Every selected scalar field that is not part of an aggregation \
        must be included in the by-arguments of the query. Missing fields: {}",
            missing_fields.join(", ")
        )))
    }
}

/// Cross checks that the requested order-bys of the request are valid with regard to the requested group bys.
/// Every ordered field must be present in the group by as well, except aggregation & relevance orderings, which are always valid.
fn verify_orderings(orderings: &[OrderBy], group_by: &[ScalarFieldRef]) -> QueryGraphBuilderResult<()> {
    let mut missing_fields = vec![];

    for ordering in orderings {
        if let OrderBy::Scalar(by_scalar) = ordering
            && !group_by.contains(&by_scalar.field)
        {
            missing_fields.push(by_scalar.field.name().to_owned());
        }
    }

    if missing_fields.is_empty() {
        Ok(())
    } else {
        Err(QueryGraphBuilderError::InputError(format!(
            "Every field used for orderBy must be included in the by-arguments of the query. Missing fields: {}",
            missing_fields.join(", ")
        )))
    }
}

/// Cross checks that every scalar field used in `having` is either an aggregate or contained in the selectors.
fn verify_having(having: Option<&Filter>, selectors: &[AggregationSelection]) -> QueryGraphBuilderResult<()> {
    if let Some(filter) = having {
        let having_fields: Vec<&ScalarFieldRef> = collect_scalar_fields(filter);
        let selector_fields: Vec<&ScalarFieldRef> = selectors
            .iter()
            .filter_map(|selector| match selector {
                AggregationSelection::Field(field) => Some(field),
                _ => None,
            })
            .collect();

        let missing_fields: Vec<String> = having_fields
            .into_iter()
            .filter_map(|field| {
                if selector_fields.contains(&field) {
                    None
                } else {
                    Some(field.name().to_owned())
                }
            })
            .collect();

        if missing_fields.is_empty() {
            Ok(())
        } else {
            Err(QueryGraphBuilderError::InputError(format!(
                "Every field used in `having` filters must either be an aggregation filter or be included in the selection of the query. Missing fields: {}",
                missing_fields.join(", ")
            )))
        }
    } else {
        Ok(())
    }
}

/// Collects all flat scalar fields that are used in the having filter.
fn collect_scalar_fields(filter: &Filter) -> Vec<&ScalarFieldRef> {
    match filter {
        Filter::And(inner) => inner.iter().flat_map(collect_scalar_fields).collect(),
        Filter::Or(inner) => inner.iter().flat_map(collect_scalar_fields).collect(),
        Filter::Not(inner) => inner.iter().flat_map(collect_scalar_fields).collect(),
        Filter::Scalar(sf) => sf.scalar_fields(),
        // Referenced fields in an aggregation filter need to be grouped by too.
        Filter::Aggregation(af) => collect_aggregate_field_refs(af.filter()),
        _ => unreachable!(),
    }
}

/// Collects all referenced fields that are used in an aggregate filter
fn collect_aggregate_field_refs(filter: &Filter) -> Vec<&ScalarFieldRef> {
    match filter {
        Filter::And(inner) => inner.iter().flat_map(collect_aggregate_field_refs).collect(),
        Filter::Or(inner) => inner.iter().flat_map(collect_aggregate_field_refs).collect(),
        Filter::Not(inner) => inner.iter().flat_map(collect_aggregate_field_refs).collect(),
        Filter::Scalar(sf) => sf.as_field_ref().map(|sf| vec![sf]).unwrap_or_default(),
        Filter::Aggregation(af) => collect_aggregate_field_refs(af.filter()),
        _ => unreachable!(),
    }
}

fn extract_grouping(value: ParsedInputValue<'_>) -> QueryGraphBuilderResult<Vec<ScalarFieldRef>> {
    match value {
        ParsedInputValue::ScalarField(field) => Ok(vec![field]),

        ParsedInputValue::List(list) if !list.is_empty() => list
            .into_iter()
            .map(|item| Ok(item.try_into()?))
            .collect::<QueryGraphBuilderResult<Vec<ScalarFieldRef>>>(),

        ParsedInputValue::List(list) if list.is_empty() => Err(QueryGraphBuilderError::InputError(
            "At least one selection is required for the `by` argument.".to_owned(),
        )),

        _ => Err(QueryGraphBuilderError::InputError(
            "Expected parsing to guarantee either a single enum or a list of enums is provided for group by `by` arg."
                .to_owned(),
        )),
    }
}
