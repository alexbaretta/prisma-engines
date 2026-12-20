use super::{utils::get_relation_load_strategy, *};
use crate::{ManyRecordsQuery, QueryOption, QueryOptions, ReadQuery, query_document::ParsedField};
use query_structure::Model;
use schema::QuerySchema;

pub(crate) fn find_many(
    field: ParsedField<'_>,
    model: Model,
    query_schema: &QuerySchema,
) -> QueryGraphBuilderResult<ReadQuery> {
    let query = find_many_with_options(field, model, QueryOptions::none(), query_schema)?;
    // Prisma Lossless fork (raw SQL sweep, I-L): several rows are locked in the order of the
    // statement, so a locking findMany states it (without one the lock order is the plan's).
    if let ReadQuery::ManyRecordsQuery(ManyRecordsQuery { args, .. }) = &query
        && args.row_lock.is_some()
        && args.order_by.is_empty()
    {
        return Err(QueryGraphBuilderError::InputError(
            "`rowLock` on `findMany` needs an `orderBy`: rows are locked in the statement's order.".into(),
        ));
    }
    Ok(query)
}

pub(crate) fn find_many_or_throw(
    field: ParsedField<'_>,
    model: Model,
    query_schema: &QuerySchema,
) -> QueryGraphBuilderResult<ReadQuery> {
    find_many_with_options(field, model, QueryOption::ThrowOnEmpty.into(), query_schema)
}

#[inline]
pub(super) fn find_many_with_options(
    field: ParsedField<'_>,
    model: Model,
    options: QueryOptions,
    query_schema: &QuerySchema,
) -> QueryGraphBuilderResult<ReadQuery> {
    let args = extractors::extract_query_args(field.arguments, &model)?;
    let name = field.name;
    let alias = field.alias;
    let nested_fields = field.nested_fields.unwrap().fields;
    let selection_order: Vec<String> = utils::collect_selection_order(&nested_fields);
    let selected_fields = utils::collect_selected_fields(&nested_fields, args.distinct.clone(), &model, query_schema)?;
    let nested = utils::collect_nested_queries(nested_fields, &model, query_schema)?;

    let selected_fields = utils::merge_relation_selections(selected_fields, None, &nested);
    let selected_fields = utils::merge_cursor_fields(selected_fields, &args.cursor);

    let relation_load_strategy =
        get_relation_load_strategy(args.relation_load_strategy, Some(&args), &nested, query_schema)?;

    Ok(ReadQuery::ManyRecordsQuery(ManyRecordsQuery {
        name,
        alias,
        model,
        args,
        selected_fields,
        nested,
        selection_order,
        options,
        relation_load_strategy,
    }))
}
