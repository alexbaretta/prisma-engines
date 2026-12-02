use std::sync::LazyLock;

use super::*;
use crate::{ArgumentListLookup, FieldPair, ParsedField, ReadQuery};
use psl::datamodel_connector::JoinStrategySupport;
use query_structure::{QueryArguments, RelationLoadStrategy, prelude::*};
use schema::{
    QuerySchema,
    constants::{aggregations::*, args},
};

pub fn collect_selection_order(from: &[FieldPair<'_>]) -> Vec<String> {
    from.iter()
        .map(|pair| {
            pair.parsed_field
                .alias
                .clone()
                .unwrap_or_else(|| pair.parsed_field.name.clone())
        })
        .collect()
}

/// Creates a `FieldSelection` from a query selection.
/// Automatically adds model IDs to the selected fields as well.
pub fn collect_selected_fields(
    from_pairs: &[FieldPair<'_>],
    distinct: Option<FieldSelection>,
    model: &Model,
    query_schema: &QuerySchema,
) -> QueryGraphBuilderResult<FieldSelection> {
    let model_id = model.shard_aware_primary_identifier();
    let selected_fields = pairs_to_selections(model, from_pairs, query_schema)?;

    let selection = FieldSelection::new(selected_fields);
    let selection = model_id.merge(selection);

    // Distinct fields are always selected because we are processing them in-memory
    if let Some(distinct) = distinct {
        Ok(selection.merge(distinct))
    } else {
        Ok(selection)
    }
}

/// Creates a `FieldSelection` from a query selection, which contains only scalar fields.
/// Automatically adds model IDs to the selected fields as well.
pub fn collect_selected_scalars(from_pairs: &[FieldPair<'_>], model: &Model) -> FieldSelection {
    let model_id = model.shard_aware_primary_identifier();
    let selected_fields = pairs_to_scalar_selections(model, from_pairs);
    let selection = FieldSelection::new(selected_fields);

    model_id.merge(selection)
}

fn pairs_to_scalar_selections<T>(parent: T, pairs: &[FieldPair<'_>]) -> Vec<SelectedField>
where
    T: Into<ParentContainer>,
{
    let parent: ParentContainer = parent.into();

    pairs
        .iter()
        .filter_map(|pair| parent.find_field(&pair.parsed_field.name))
        .filter_map(|field| field.into_scalar())
        .map(SelectedField::from)
        .collect()
}

fn pairs_to_selections<T>(
    parent: T,
    pairs: &[FieldPair<'_>],
    query_schema: &QuerySchema,
) -> QueryGraphBuilderResult<Vec<SelectedField>>
where
    T: Into<ParentContainer>,
{
    let should_collect_relation_selection = query_schema.can_resolve_relation_with_joins();

    let parent = parent.into();

    let mut selected_fields = Vec::new();

    for pair in pairs {
        let field = parent.find_field(&pair.parsed_field.name);

        match (pair.parsed_field.clone(), field) {
            (pf, Some(Field::Relation(rf))) => {
                let fields = rf.scalar_fields().into_iter().map(SelectedField::from);

                selected_fields.extend(fields);

                if should_collect_relation_selection {
                    selected_fields.push(extract_relation_selection(pf, rf, query_schema)?);
                }
            }

            (_, Some(Field::Scalar(sf))) => {
                selected_fields.push(sf.into());
            }

            (pf, Some(Field::Composite(cf))) => {
                selected_fields.push(extract_composite_selection(pf, cf, query_schema)?);
            }

            (pf, None) if pf.name == UNDERSCORE_COUNT => match parent {
                ParentContainer::Model(ref model) => {
                    selected_fields.extend(extract_relation_count_selections(pf, model)?);
                }
                ParentContainer::CompositeType(_) => {
                    unreachable!("Unexpected relation aggregation selection inside a composite type query")
                }
            },

            (pf, None) => unreachable!(
                "Field '{}' does not exist on enclosing type and is not a known virtual field",
                pf.name
            ),
        }
    }

    Ok(selected_fields)
}

fn extract_composite_selection(
    pf: ParsedField<'_>,
    cf: CompositeFieldRef,
    query_schema: &QuerySchema,
) -> QueryGraphBuilderResult<SelectedField> {
    let object = pf
        .nested_fields
        .expect("Invalid composite query shape: Composite field selected without sub-selection.");

    let typ = cf.typ();

    Ok(SelectedField::Composite(CompositeSelection {
        field: cf,
        selections: pairs_to_selections(typ, &object.fields, query_schema)?,
    }))
}

fn extract_relation_selection(
    pf: ParsedField<'_>,
    rf: RelationFieldRef,
    query_schema: &QuerySchema,
) -> QueryGraphBuilderResult<SelectedField> {
    let object = pf
        .nested_fields
        .expect("Invalid relation query shape: Relation field selected without sub-selection.");

    let related_model = rf.related_model();

    Ok(SelectedField::Relation(RelationSelection {
        field: rf,
        args: extract_query_args(pf.arguments, &related_model)?,
        result_fields: collect_selection_order(&object.fields),
        selections: pairs_to_selections(related_model, &object.fields, query_schema)?,
    }))
}

fn extract_relation_count_selections(
    pf: ParsedField<'_>,
    model: &Model,
) -> QueryGraphBuilderResult<Vec<SelectedField>> {
    let object = pf
        .nested_fields
        .expect("Invalid query shape: relation aggregation virtual field selected without relations to aggregate.");

    object
        .fields
        .into_iter()
        .map(|mut nested_pair| -> QueryGraphBuilderResult<_> {
            let rf = model
                .fields()
                .find_from_relation_fields(&nested_pair.parsed_field.name)
                .expect("Selected relation in relation aggregation virtual field must exist on the model");

            let filter = nested_pair
                .parsed_field
                .arguments
                .lookup(args::WHERE)
                .map(|where_arg| extract_filter(where_arg.value.try_into()?, rf.related_model()))
                .transpose()?;

            Ok(SelectedField::Virtual(VirtualSelection::RelationCount(rf, filter)))
        })
        .collect()
}

pub(crate) fn collect_nested_queries(
    from: Vec<FieldPair<'_>>,
    model: &Model,
    query_schema: &QuerySchema,
) -> QueryGraphBuilderResult<Vec<ReadQuery>> {
    from.into_iter()
        .filter_map(|pair| {
            if is_aggr_selection(&pair) {
                return None;
            }

            let model_field = model.fields().find_from_all(&pair.parsed_field.name).unwrap();

            match model_field {
                Field::Scalar(_) => None,
                Field::Composite(_) => None,
                Field::Relation(ref rf) => {
                    let model = rf.related_model();
                    let parent = rf.clone();

                    Some(related::find_related(pair.parsed_field, parent, model, query_schema))
                }
            }
        })
        .collect::<QueryGraphBuilderResult<Vec<ReadQuery>>>()
}

/// Performs a lookahead based on the nested queries and merges fields required
/// to resolve the nested queries.
/// A lookback on the parent is also performed to ensure that fields required for
/// resolving the parent relation are present.
pub(crate) fn merge_relation_selections(
    selected_fields: FieldSelection,
    parent_relation: Option<RelationFieldRef>,
    nested_queries: &[ReadQuery],
) -> FieldSelection {
    // Context: We are on the child model when calling this function.
    let selected_fields = if let Some(rf) = parent_relation {
        let field = rf.related_field();
        selected_fields.merge(field.linking_fields())
    } else {
        selected_fields
    };

    let nested: Vec<_> = nested_queries
        .iter()
        .map(|nested_query| {
            if let ReadQuery::RelatedRecordsQuery(rq) = nested_query {
                rq.parent_field.linking_fields()
            } else {
                unreachable!()
            }
        })
        .collect();

    selected_fields.merge(FieldSelection::union(nested))
}

/// Ensures that if a cursor is provided, its fields are also selected.
/// Necessary for post-processing of unstable orderings with cursor operations.
pub fn merge_cursor_fields(selected_fields: FieldSelection, cursor: &Option<SelectionResult>) -> FieldSelection {
    match cursor {
        Some(cursor) => selected_fields.merge(cursor.into()),
        None => selected_fields,
    }
}

pub(crate) fn get_relation_load_strategy(
    requested_strategy: Option<RelationLoadStrategy>,
    args: Option<&QueryArguments>,
    nested_queries: &[ReadQuery],
    query_schema: &QuerySchema,
) -> QueryGraphBuilderResult<RelationLoadStrategy> {
    static DEFAULT_RELATION_LOAD_STRATEGY: LazyLock<Option<RelationLoadStrategy>> = LazyLock::new(|| {
        std::env::var("PRISMA_RELATION_LOAD_STRATEGY")
            .map(|var| var.as_str().try_into().unwrap())
            .ok()
            .or_else(|| option_env!("PRISMA_RELATION_LOAD_STRATEGY").map(|var| var.try_into().unwrap()))
    });

    match query_schema.join_strategy_support() {
        // Connector and database version supports the `Join` strategy...
        JoinStrategySupport::Yes => match requested_strategy {
            // Prisma Lossless fork (feature G): with `strictRelationLoadStrategy`, an explicit `join`
            // is one SQL statement without an in-memory step, or an error before any statement.
            Some(RelationLoadStrategy::Join) if query_schema.strict_relation_load_strategy() => {
                match strict_join_blocker(args, nested_queries) {
                    Some(reason) => Err(QueryGraphBuilderError::InputError(format!(
                        "`relationLoadStrategy: 'join'` cannot run as one SQL statement: {reason}. \
                         `strictRelationLoadStrategy` is set in the client generator block, so the query \
                         does not fall back to the `query` strategy; change the query or leave \
                         `relationLoadStrategy` unset for it."
                    ))),
                    None => Ok(RelationLoadStrategy::Join),
                }
            }
            // But incoming query cannot be resolved with joins.
            _ if !query_can_be_resolved_with_joins(args, nested_queries) => {
                // So we fallback to the `Query` one.
                Ok(RelationLoadStrategy::Query)
            }
            // But requested strategy is `Query`.
            Some(RelationLoadStrategy::Query) => Ok(RelationLoadStrategy::Query),
            // Or requested strategy is `Join`.
            Some(RelationLoadStrategy::Join) => Ok(RelationLoadStrategy::Join),
            // or there's none selected: the client generator's `relationLoadStrategy` (Prisma Lossless
            // fork, feature G), then the env var (an engine test knob), else `Join`.
            None => Ok(query_schema
                .default_relation_load_strategy()
                .or(*DEFAULT_RELATION_LOAD_STRATEGY)
                .unwrap_or(RelationLoadStrategy::Join)),
        },
        // Connector supports `Join` strategy but database version does not...
        JoinStrategySupport::UnsupportedDbVersion => match requested_strategy {
            // So we error out if the requested strategy is `Join`.
            Some(RelationLoadStrategy::Join) => Err(QueryGraphBuilderError::InputError(
                "`relationLoadStrategy: join` is not available for MySQL < 8.0.14 and MariaDB.".into(),
            )),
            // Otherwise we fallback to the `Query` one. (This makes the default relation load strategy `Query` for database versions that do not support joins.)
            Some(RelationLoadStrategy::Query) | None => Ok(RelationLoadStrategy::Query),
        },
        // Connectors does not support the join strategy so we always fallback to the `Query` one.
        JoinStrategySupport::No => Ok(RelationLoadStrategy::Query),
        // TODO: Resolve the join strategy when initializing the query compiler.
        JoinStrategySupport::UnknownYet => Ok(RelationLoadStrategy::Query),
    }
}

fn query_can_be_resolved_with_joins(args: Option<&QueryArguments>, nested_queries: &[ReadQuery]) -> bool {
    args.is_none_or(|args| args.cursor.is_none() && !distinct_needs_queries(args))
        && !nested_queries.iter().any(|q| match q {
            ReadQuery::RelatedRecordsQuery(q) => q.has_cursor(),
            _ => false,
        })
        && !nested_distinct_needs_queries(nested_queries)
}

/// Prisma Lossless fork (feature C): a `distinct` the join strategy would apply in memory (its
/// `orderBy` does not start with the distinct fields) runs in SQL under the query strategy instead,
/// on PostgreSQL (see `QueryArguments::distinct_by_window`).
fn distinct_needs_queries(args: &QueryArguments) -> bool {
    args.distinct_by_window() && !args.can_distinct_in_db(RelationLoadStrategy::Join)
}

/// The same for nested one-to-many reads at any depth. Many-to-many reads keep their `distinct` in
/// memory under both strategies, so they do not need the query strategy.
fn nested_distinct_needs_queries(nested_queries: &[ReadQuery]) -> bool {
    nested_queries.iter().any(|q| match q {
        ReadQuery::RelatedRecordsQuery(q) => {
            (!q.parent_field.relation().is_many_to_many() && distinct_needs_queries(&q.args))
                || nested_distinct_needs_queries(&q.nested)
        }
        _ => false,
    })
}

/// Prisma Lossless fork (feature G): why a query cannot run under the join strategy as one SQL
/// statement without an in-memory step, if it cannot: a `cursor` anywhere (the join strategy falls
/// back to the query strategy), or a `distinct` the join strategy cannot run as `DISTINCT ON` (it
/// falls back, or keeps the step in memory). The reversal for a negative `take` is allowed: it adds
/// no statement and transfers no extra row.
fn strict_join_blocker(args: Option<&QueryArguments>, nested_queries: &[ReadQuery]) -> Option<String> {
    args.and_then(|args| args_join_blocker(args, None))
        .or_else(|| nested_join_blocker(nested_queries, &[]))
}

fn nested_join_blocker(nested_queries: &[ReadQuery], path: &[&str]) -> Option<String> {
    nested_queries.iter().find_map(|q| match q {
        ReadQuery::RelatedRecordsQuery(q) => {
            let path = path.iter().copied().chain([q.parent_field.name()]).collect::<Vec<_>>();
            let many_to_many = q.parent_field.relation().is_many_to_many();
            args_join_blocker(&q.args, Some((&path.join("."), many_to_many)))
                .or_else(|| nested_join_blocker(&q.nested, &path))
        }
        _ => None,
    })
}

/// `relation`: the relation path of a nested read and whether it is many-to-many; `None` at the
/// top level.
fn args_join_blocker(args: &QueryArguments, relation: Option<(&str, bool)>) -> Option<String> {
    let place = relation.map_or_else(|| "on the query".to_owned(), |(path, _)| format!("on `{path}`"));

    if args.cursor.is_some() {
        return Some(format!("a `cursor` {place} needs the `query` strategy"));
    }

    if args.requires_inmemory_distinct(RelationLoadStrategy::Join) {
        let postgres = args.model().dm.schema.connector.flavour() == psl::datamodel_connector::Flavour::Postgres;
        let why = if !postgres {
            "the database has no `DISTINCT ON`"
        } else if relation.is_some_and(|(_, many_to_many)| many_to_many) {
            "a many-to-many relation is never de-duplicated in SQL"
        } else if !args.distinct_by_window() {
            "a `@db.Json` or `@db.Xml` field cannot be compared in SQL"
        } else {
            "`orderBy` does not start with the `distinct` fields"
        };
        return Some(format!("the `distinct` {place} cannot be a `DISTINCT ON` ({why})"));
    }

    None
}

pub(crate) fn extract_selected_fields(
    nested_fields: Vec<FieldPair<'_>>,
    model: &Model,
    query_schema: &QuerySchema,
) -> crate::QueryGraphBuilderResult<(FieldSelection, Vec<String>, Vec<ReadQuery>)> {
    let selection_order = utils::collect_selection_order(&nested_fields);
    let selected_fields = utils::collect_selected_fields(&nested_fields, None, model, query_schema)?;
    let nested = utils::collect_nested_queries(nested_fields, model, query_schema)?;
    let selected_fields = utils::merge_relation_selections(selected_fields, None, &nested);

    Ok((selected_fields, selection_order, nested))
}
