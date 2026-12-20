use itertools::Itertools;
use quaint::ast::*;
use query_structure::*;

use crate::{
    context::Context,
    cursor_condition,
    filter::FilterBuilder,
    model_extensions::{AsColumn, AsColumns, AsTable, ColumnStyle},
    nested_aggregations,
    ordering::{OrderByBuilder, OrderByDefinition},
    sql_trace::SqlTraceComment,
};

pub trait SelectDefinition {
    fn into_select<'a>(
        self,
        _: &Model,
        virtual_selections: impl IntoIterator<Item = &'a VirtualSelection>,
        ctx: &Context<'_>,
    ) -> (Select<'static>, Vec<Expression<'static>>);
}

impl SelectDefinition for Filter {
    fn into_select<'a>(
        self,
        model: &Model,
        virtual_selections: impl IntoIterator<Item = &'a VirtualSelection>,
        ctx: &Context<'_>,
    ) -> (Select<'static>, Vec<Expression<'static>>) {
        let args = QueryArguments::from((model.clone(), self));
        args.into_select(model, virtual_selections, ctx)
    }
}

impl SelectDefinition for &Filter {
    fn into_select<'a>(
        self,
        model: &Model,
        virtual_selections: impl IntoIterator<Item = &'a VirtualSelection>,
        ctx: &Context<'_>,
    ) -> (Select<'static>, Vec<Expression<'static>>) {
        self.clone().into_select(model, virtual_selections, ctx)
    }
}

impl SelectDefinition for Select<'static> {
    fn into_select<'a>(
        self,
        _: &Model,
        _: impl IntoIterator<Item = &'a VirtualSelection>,
        _ctx: &Context<'_>,
    ) -> (Select<'static>, Vec<Expression<'static>>) {
        (self, vec![])
    }
}

impl SelectDefinition for QueryArguments {
    fn into_select<'a>(
        self,
        model: &Model,
        virtual_selections: impl IntoIterator<Item = &'a VirtualSelection>,
        ctx: &Context<'_>,
    ) -> (Select<'static>, Vec<Expression<'static>>) {
        let limit = if self.ignore_take { None } else { self.take.abs() };
        let skip = if self.ignore_skip { 0 } else { self.skip.unwrap_or(0) };

        let UnorderedSelect {
            select,
            order_by,
            aggregation_columns,
        } = unordered_select(&self, model, virtual_selections, ctx);

        let select_ast = select.offset(skip as usize);

        let select_ast = order_by
            .iter()
            .fold(select_ast, |acc, o| acc.order_by(o.order_definition.clone()));

        let select_ast = if let Some(distinct) = self.distinct {
            let distinct_fields = ModelProjection::from(distinct)
                .as_columns(ctx)
                .map(Expression::from)
                .collect_vec();

            select_ast.distinct_on(distinct_fields)
        } else {
            select_ast
        };

        let select_ast = match limit {
            Some(limit) => select_ast.limit(limit as usize),
            None => select_ast,
        };
        // Prisma Lossless fork (raw SQL sweep, I-L): only the root model's rows, by its table's name.
        let select_ast = match self.row_lock {
            Some(mode) => select_ast.lock_rows(crate::row_lock_mode(mode), model.db_name().to_owned()),
            None => select_ast,
        };
        (select_ast, aggregation_columns)
    }
}

/// A records query before its `ORDER BY`, `DISTINCT ON`, `OFFSET` and `LIMIT`: the table with every
/// join the ordering, nested aggregations and filters need, and the filter and cursor condition.
pub(crate) struct UnorderedSelect {
    pub(crate) select: Select<'static>,
    /// The ordering, already reversed for a negative `take`.
    pub(crate) order_by: Vec<OrderByDefinition>,
    /// Columns of the nested aggregations (e.g. relation counts) to add to the selection.
    pub(crate) aggregation_columns: Vec<Expression<'static>>,
}

pub(crate) fn unordered_select<'a>(
    args: &QueryArguments,
    model: &Model,
    virtual_selections: impl IntoIterator<Item = &'a VirtualSelection>,
    ctx: &Context<'_>,
) -> UnorderedSelect {
    let order_by_definitions = OrderByBuilder::default().build(args, ctx);
    let cursor_condition = cursor_condition::build(args, model, &order_by_definitions, ctx);
    let aggregation_joins = nested_aggregations::build(virtual_selections, ctx);

    let (filter, filter_joins) = args
        .filter
        .clone()
        .map(|f| FilterBuilder::with_top_level_joins().visit_filter(f, ctx))
        .unwrap_or((ConditionTree::NoCondition, None));

    let conditions = match (filter, cursor_condition) {
        (ConditionTree::NoCondition, cursor) => cursor,
        (filter, ConditionTree::NoCondition) => filter,
        (filter, cursor) => ConditionTree::and(filter, cursor),
    };

    // Add joins necessary to the ordering
    let joined_table = order_by_definitions
        .iter()
        .flat_map(|j| &j.joins)
        .fold(model.as_table(ctx), |acc, join| acc.join(join.clone().data));

    // Add joins necessary to the nested aggregations
    let joined_table = aggregation_joins
        .joins
        .into_iter()
        .fold(joined_table, |acc, join| acc.join(join.data));

    let joined_table = if let Some(filter_joins) = filter_joins {
        filter_joins
            .into_iter()
            .fold(joined_table, |acc, join| acc.join(join.data))
    } else {
        joined_table
    };

    let select = Select::from_table(joined_table)
        .so_that(conditions)
        .add_traceparent(ctx.traceparent);

    UnorderedSelect {
        select,
        order_by: order_by_definitions,
        aggregation_columns: aggregation_joins.columns,
    }
}

pub fn get_records<'a, T>(
    model: &Model,
    columns: impl Iterator<Item = Column<'static>>,
    virtual_selections: impl IntoIterator<Item = &'a VirtualSelection>,
    query_arguments: T,
    ctx: &Context<'_>,
) -> Select<'static>
where
    T: SelectDefinition,
{
    let (select, additional_selection_set) = query_arguments.into_select(model, virtual_selections, ctx);
    let select = columns.fold(select, |acc, col| acc.column(col));

    let select = select.add_traceparent(ctx.traceparent);

    additional_selection_set
        .into_iter()
        .fold(select, |acc, col| acc.value(col))
}

/// Generates a query of the form:
/// ```sql
/// SELECT
///     COUNT(*),
///     SUM(`float`),
///     SUM(`int`),
///     AVG(`float`),
///     AVG(`int`),
///     MIN(`float`),
///     MIN(`int`),
///     MAX(`float`),
///     MAX(`int`)
/// FROM
///     (
///         SELECT
///             `Table`.`id`,
///             `Table`.`float`,
///             `Table`.`int`
///         FROM
///             `Table`
///         WHERE
///             1 = 1
///     ) AS `sub`;
/// ```
/// Important note: Do not use the AsColumn trait here as we need to construct column references that are relative,
/// not absolute - e.g. `SELECT "field" FROM (...)` NOT `SELECT "full"."path"."to"."field" FROM (...)`.
pub fn aggregate(
    model: &Model,
    selections: &[AggregationSelection],
    args: QueryArguments,
    ctx: &Context<'_>,
) -> Select<'static> {
    // Prisma Lossless fork (H-12 P1): with `_metrics`, one SELECT over the model's rows, so each
    // metric's FILTER condition can reference any column (`take`, `skip`, `cursor` and `orderBy` are
    // refused with metrics when the query is built).
    if selections
        .iter()
        .any(|selection| matches!(selection, AggregationSelection::Metrics { .. }))
    {
        let UnorderedSelect { select, .. } = unordered_select(&args, model, &[], ctx);
        return selections.iter().fold(select, |acc, sel| {
            apply_aggregate_selections(acc, sel, ctx, ColumnStyle::ExplicitTable)
        });
    }

    let columns = extract_columns(model, selections, ctx);
    let sub_query = get_records(model, columns.into_iter(), &[], args, ctx);
    let sub_table = Table::from(sub_query).alias("sub");
    selections.iter().fold(
        Select::from_table(sub_table).add_traceparent(ctx.traceparent),
        |acc, sel| apply_aggregate_selections(acc, sel, ctx, ColumnStyle::ImplicitTable),
    )
}

pub fn group_by_aggregate(
    model: &Model,
    args: QueryArguments,
    selections: &[AggregationSelection],
    group_by: Vec<ScalarFieldRef>,
    having: Option<Filter>,
    group_keys: &[(ScalarFieldRef, GroupByTransform)],
    ctx: &Context<'_>,
) -> Select<'static> {
    let base_query = if group_keys.is_empty() {
        args.into_select(model, &[], ctx).0
    } else {
        transformed_group_by_select(model, args, group_keys, ctx)
    };
    let select_query = selections.iter().fold(base_query, |acc, sel| match sel {
        // Prisma Lossless fork (H-3, H-7): a transformed field is selected as its group key, under its
        // own name.
        AggregationSelection::Field(field) => match transform_of(group_keys, field) {
            Some(transform) => acc.value(group_key(field, transform, ctx).alias(field.db_name().to_owned())),
            None => apply_aggregate_selections(acc, sel, ctx, ColumnStyle::ExplicitTable),
        },
        _ => apply_aggregate_selections(acc, sel, ctx, ColumnStyle::ExplicitTable),
    });

    let grouped =
        group_by.into_iter().fold(
            select_query.add_traceparent(ctx.traceparent),
            |query, field| match transform_of(group_keys, &field) {
                Some(transform) => query.group_by(group_key(&field, transform, ctx)),
                None => query.group_by(field.as_column(ctx)),
            },
        );

    match having {
        Some(filter) => {
            let cond = FilterBuilder::without_top_level_joins().visit_filter(filter, ctx);

            grouped.having(cond)
        }
        None => grouped,
    }
}

fn transform_of(group_keys: &[(ScalarFieldRef, GroupByTransform)], field: &ScalarFieldRef) -> Option<GroupByTransform> {
    group_keys
        .iter()
        .find(|(candidate, _)| candidate == field)
        .map(|(_, transform)| transform.clone())
}

/// Prisma Lossless fork (H-7): the alias of the lateral subquery holding the unnested elements.
const UNNESTED_TABLE: &str = "__prisma_unnest";
const UNNESTED_COLUMN: &str = "element";

/// The expression a transformed field is selected, grouped and ordered by.
///
/// - H-3: `date_trunc(unit, column)`; for `timestamptz` in UTC (`date_trunc(unit, column, 'UTC')`), so
///   buckets match Prisma's UTC `timestamp` columns.
/// - H-7: the element of the lateral `jsonb_array_elements` of the column.
/// - H-12 P2: the text of that element, computed once in the lateral subquery (see
///   `unnested_elements`), so the select, the grouping and the ordering reference one column.
fn group_key(field: &ScalarFieldRef, transform: GroupByTransform, ctx: &Context<'_>) -> Expression<'static> {
    match transform {
        GroupByTransform::Truncate(unit) => {
            let timestamptz = field.native_type().is_some_and(|nt| nt.name() == "Timestamptz");
            date_trunc(field.as_column(ctx), unit.as_str(), timestamptz)
        }
        GroupByTransform::Unnest | GroupByTransform::UnnestStrings(_) => {
            Column::from((UNNESTED_TABLE, UNNESTED_COLUMN)).into()
        }
    }
}

/// Prisma Lossless fork (H-7, H-12 P2): the lateral subquery of an unnested field, one row per
/// element in the column `element`:
/// - H-7: `SELECT jsonb_array_elements(<field>) AS element`;
/// - H-12 P2: `SELECT <text of e.v> AS element FROM (SELECT jsonb_array_elements(<array at path>) AS v)
///   AS e`. A non-string element fails the statement with an error naming the field, the path and the
///   element. The key is computed here once: repeating it in the select, the grouping and the
///   ordering would bind its message as distinct parameters, and PostgreSQL would not recognize the
///   grouped expression.
fn unnested_elements(field: &ScalarFieldRef, transform: &GroupByTransform, ctx: &Context<'_>) -> Select<'static> {
    let elements = json_array_elements(unnested_array(field, transform, ctx));
    match transform {
        GroupByTransform::UnnestStrings(strings) => {
            let scan = Select::default().value(elements.alias(UNNESTED_VALUE));
            Select::from_table(Table::from(scan).alias(UNNESTED_SCAN)).value(
                json_string_element(
                    Column::from((UNNESTED_SCAN, UNNESTED_VALUE)),
                    format!(
                        "unnest: an element of `{}` at path {:?} is not a JSON string: ",
                        field.name(),
                        strings.path
                    ),
                )
                .alias(UNNESTED_COLUMN),
            )
        }
        _ => Select::default().value(elements.alias(UNNESTED_COLUMN)),
    }
}

/// Prisma Lossless fork (H-12 P2): the inner scan of the strings' lateral subquery.
const UNNESTED_SCAN: &str = "__prisma_e";
const UNNESTED_VALUE: &str = "v";

/// Prisma Lossless fork (H-7, H-12 P2): the JSON array a field is unnested from: the column, or the
/// value at the path.
fn unnested_array(field: &ScalarFieldRef, transform: &GroupByTransform, ctx: &Context<'_>) -> Expression<'static> {
    match transform {
        GroupByTransform::UnnestStrings(strings) if !strings.path.is_empty() => {
            json_extract(field.as_column(ctx), JsonPath::array(strings.path.clone()), false).into()
        }
        _ => field.as_column(ctx).into(),
    }
}

/// Prisma Lossless fork (H-12 P2): the element filters of the strings at a JSON path, in byte order.
fn unnested_strings_condition(
    field: &ScalarFieldRef,
    transform: &GroupByTransform,
    ctx: &Context<'_>,
) -> Option<ConditionTree<'static>> {
    let GroupByTransform::UnnestStrings(strings) = transform else {
        return None;
    };
    let key = || group_key(field, transform.clone(), ctx);
    let conditions: Vec<Expression<'static>> = strings
        .starts_with
        .iter()
        .map(|prefix| text_starts_with(key(), prefix.clone()))
        .chain(
            strings
                .gt
                .iter()
                .map(|gt| Expression::from(collate_c(key())).greater_than(gt.clone()).into()),
        )
        .collect();
    (!conditions.is_empty()).then(|| ConditionTree::And(conditions))
}

/// The grouped query's select with its filter, `OFFSET`, `LIMIT` and `ORDER BY`, where an ordering by
/// a transformed field sorts by its group key. The order definitions align with `args.order_by`. An
/// unnested field adds `INNER JOIN LATERAL (SELECT jsonb_array_elements(<field>) AS element) ON TRUE`:
/// one row per element, none for a row without an array.
fn transformed_group_by_select(
    model: &Model,
    args: QueryArguments,
    group_keys: &[(ScalarFieldRef, GroupByTransform)],
    ctx: &Context<'_>,
) -> Select<'static> {
    let limit = if args.ignore_take { None } else { args.take.abs() };
    let skip = if args.ignore_skip { 0 } else { args.skip.unwrap_or(0) };
    let UnorderedSelect { select, order_by, .. } = unordered_select(&args, model, &[], ctx);

    let select =
        group_keys
            .iter()
            .filter(|(_, transform)| transform.is_unnest())
            .fold(select, |select, (field, transform)| {
                let select = select.inner_join(
                    Table::from(unnested_elements(field, transform, ctx))
                        .alias(UNNESTED_TABLE)
                        .on(ConditionTree::NoCondition)
                        .lateral(),
                );
                match unnested_strings_condition(field, transform, ctx) {
                    Some(condition) => select.and_where(condition),
                    None => select,
                }
            });

    let select =
        args.order_by
            .iter()
            .zip(order_by)
            .fold(select.offset(skip as usize), |select, (ordering, definition)| {
                let transformed_field = match ordering {
                    OrderBy::Scalar(o) if o.path.is_empty() => {
                        transform_of(group_keys, &o.field).map(|transform| (&o.field, transform))
                    }
                    _ => None,
                };
                match transformed_field {
                    // H-12 P2: byte order, the order of the `gt` cursor.
                    Some((field, transform @ GroupByTransform::UnnestStrings(_))) => select.order_by((
                        Expression::from(collate_c(group_key(field, transform, ctx))),
                        definition.order_definition.1,
                    )),
                    Some((field, transform)) => {
                        select.order_by((group_key(field, transform, ctx), definition.order_definition.1))
                    }
                    None => select.order_by(definition.order_definition),
                }
            });

    match limit {
        Some(limit) => select.limit(limit as usize),
        None => select,
    }
}

fn apply_aggregate_selections(
    select: Select<'static>,
    selection: &AggregationSelection,
    ctx: &Context,
    col_style: ColumnStyle,
) -> Select<'static> {
    match selection {
        // Prisma Lossless fork (H-12 P1).
        AggregationSelection::Metrics { metrics, .. } => {
            metrics
                .iter()
                .zip(selection.identifiers())
                .fold(select, |select, (metric, identifier)| {
                    select.value(metric_expression(metric, ctx).alias(identifier.db_alias().into_owned()))
                })
        }

        // Prisma Lossless fork (H-4).
        AggregationSelection::ElementCount(fields) => {
            fields
                .iter()
                .zip(selection.identifiers())
                .fold(select, |select, (field, identifier)| {
                    select.value(
                        json_array_elements_count(field.as_column_with_style(ctx, col_style))
                            .alias(identifier.db_alias().into_owned()),
                    )
                })
        }
        AggregationSelection::ElementSum { fields, element_paths } => fields
            .iter()
            .zip(element_paths)
            .zip(selection.identifiers())
            .fold(select, |select, ((field, path), identifier)| {
                select.value(
                    json_array_elements_sum(field.as_column_with_style(ctx, col_style), path.clone())
                        .alias(identifier.db_alias().into_owned()),
                )
            }),

        AggregationSelection::Field(field) => {
            select.column(field.as_column_with_style(ctx, col_style).set_is_selected(true))
        }

        AggregationSelection::Count { .. } => selection.identifiers().fold(select, |select, next_field| {
            let expr = match next_field.field {
                SelectionField::All => asterisk(),
                SelectionField::Scalar(field) => field.as_column_with_style(ctx, col_style).into(),
                SelectionField::Metric(_) => unreachable!("_count selects fields, not metrics"),
            };
            select.value(count(expr).alias(next_field.db_alias().into_owned()))
        }),

        AggregationSelection::Average(_) => selection.identifiers().fold(select, |select, next_field| {
            select.value(
                avg(next_field
                    .field
                    .as_scalar()
                    .unwrap()
                    .as_column_with_style(ctx, col_style))
                .alias(next_field.db_alias().into_owned()),
            )
        }),

        AggregationSelection::Sum(_) => selection.identifiers().fold(select, |select, next_field| {
            select.value(
                sum(next_field
                    .field
                    .as_scalar()
                    .unwrap()
                    .as_column_with_style(ctx, col_style))
                .alias(next_field.db_alias().into_owned()),
            )
        }),

        AggregationSelection::Min(_) => selection.identifiers().fold(select, |select, next_field| {
            select.value(
                min(next_field
                    .field
                    .as_scalar()
                    .unwrap()
                    .as_column_with_style(ctx, col_style)
                    .set_is_enum(next_field.typ.id.is_enum())
                    .set_is_selected(true))
                .alias(next_field.db_alias().into_owned()),
            )
        }),

        AggregationSelection::Max(_) => selection.identifiers().fold(select, |select, next_field| {
            select.value(
                max(next_field
                    .field
                    .as_scalar()
                    .unwrap()
                    .as_column_with_style(ctx, col_style)
                    .set_is_enum(next_field.typ.id.is_enum())
                    .set_is_selected(true))
                .alias(next_field.db_alias().into_owned()),
            )
        }),
    }
}

/// Prisma Lossless fork (H-12 P1): one metric, `<aggregate> [FILTER (WHERE <metric where>)]`, over the
/// model's table. Every sum is `numeric`; the metric's `where` is built without top-level joins (its
/// relation conditions become subqueries), so it can sit inside the FILTER clause.
fn metric_expression(metric: &Metric, ctx: &Context<'_>) -> Function<'static> {
    let aggregate = match &metric.kind {
        MetricKind::Count => count(asterisk()),
        MetricKind::Sum { field, json_path: None } => sum(numeric(field.as_column(ctx))),
        MetricKind::Sum {
            field,
            json_path: Some(path),
        } => sum(json_path_numeric(field.as_column(ctx), path.clone())),
        MetricKind::ElementSum {
            field,
            array_path,
            value_path,
            element_match,
        } => {
            let array: Expression<'static> = if array_path.is_empty() {
                field.as_column(ctx).into()
            } else {
                json_extract(field.as_column(ctx), JsonPath::array(array_path.clone()), false).into()
            };
            match element_match {
                None => json_array_elements_sum(array, value_path.clone()),
                Some(element_match) => json_array_elements_sum_matching(
                    array,
                    value_path.clone(),
                    JsonElementMatch::new(element_match.value_path.clone(), element_match.values.clone()),
                ),
            }
        }
    };

    match &metric.filter {
        None => aggregate,
        Some(filter) => aggregate_filter(
            aggregate,
            FilterBuilder::without_top_level_joins().visit_filter(filter.clone(), ctx),
        ),
    }
}

fn extract_columns(model: &Model, selections: &[AggregationSelection], ctx: &Context<'_>) -> Vec<Column<'static>> {
    let fields: Vec<_> = selections
        .iter()
        .flat_map(|selection| match selection {
            AggregationSelection::Field(field) => vec![field.clone()],
            AggregationSelection::Count { all: _, fields } => {
                if fields.is_empty() {
                    model
                        .primary_identifier()
                        .as_scalar_fields()
                        .expect("Primary identifier has non-scalar fields.")
                } else {
                    fields.clone()
                }
            }
            AggregationSelection::Average(fields) => fields.clone(),
            AggregationSelection::Sum(fields) => fields.clone(),
            AggregationSelection::Min(fields) => fields.clone(),
            AggregationSelection::Max(fields) => fields.clone(),
            AggregationSelection::ElementCount(fields) => fields.clone(),
            AggregationSelection::ElementSum { fields, .. } => fields.clone(),
            AggregationSelection::Metrics { .. } => {
                unreachable!("an aggregate with metrics reads the model's rows directly, not a subquery")
            }
        })
        .unique_by(|field| field.db_name().to_owned())
        .collect();

    fields.as_columns(ctx).collect()
}
