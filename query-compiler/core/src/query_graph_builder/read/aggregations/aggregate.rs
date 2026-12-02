use super::*;
use crate::{AggregateRecordsQuery, ArgumentListLookup, query_document::ParsedField};
use query_structure::{Model, RelationLoadStrategy};

pub(crate) fn aggregate(mut field: ParsedField<'_>, model: Model) -> QueryGraphBuilderResult<ReadQuery> {
    let element_path = field
        .arguments
        .lookup(schema::constants::args::ELEMENT_PATH)
        .map(|arg| arg.value);
    let metrics_arg = field
        .arguments
        .lookup(schema::constants::args::METRICS)
        .map(|arg| arg.value);
    let name = field.name;
    let alias = field.alias;
    let model = model;
    let nested_fields = field.nested_fields.unwrap().fields;
    let selection_order = collect_selection_tree(&nested_fields);
    let args = extractors::extract_query_args(field.arguments, &model)?;

    // Reject any inmemory-requiring operation for aggregations, we don't have an in-memory aggregator yet.
    if args.requires_inmemory_processing(RelationLoadStrategy::Query) {
        return Err(QueryGraphBuilderError::InputError(
            "Unable to process combination of query arguments for aggregation query. \
             Please note that it is not possible at the moment to have a null-cursor, \
             or a cursor and orderBy combination that not stable (unique)."
                .to_owned(),
        ));
    }

    let mut selectors: Vec<_> = nested_fields
        .into_iter()
        .map(|field| resolve_query(field, &model, true))
        .collect::<QueryGraphBuilderResult<_>>()?;
    apply_element_paths(&mut selectors, element_path)?;
    metrics::apply_metrics(&mut selectors, metrics_arg, &args, &model)?;

    Ok(ReadQuery::AggregateRecordsQuery(AggregateRecordsQuery {
        name,
        alias,
        model,
        selection_order,
        args,
        selectors,
        group_by: vec![],
        group_keys: vec![],
        having: None,
    }))
}
