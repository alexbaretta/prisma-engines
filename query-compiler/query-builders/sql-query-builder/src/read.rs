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

        match limit {
            Some(limit) => (select_ast.limit(limit as usize), aggregation_columns),
            None => (select_ast, aggregation_columns),
        }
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
    truncate: &[(ScalarFieldRef, DateTruncUnit)],
    ctx: &Context<'_>,
) -> Select<'static> {
    let base_query = if truncate.is_empty() {
        args.into_select(model, &[], ctx).0
    } else {
        truncated_group_by_select(model, args, truncate, ctx)
    };
    let select_query = selections.iter().fold(base_query, |acc, sel| match sel {
        // Prisma Lossless fork (H-3): a truncated field is selected as its bucket, under its own name.
        AggregationSelection::Field(field) if truncation_of(truncate, field).is_some() => {
            acc.value(truncated(field, truncation_of(truncate, field).unwrap(), ctx).alias(field.db_name().to_owned()))
        }
        _ => apply_aggregate_selections(acc, sel, ctx, ColumnStyle::ExplicitTable),
    });

    let grouped =
        group_by.into_iter().fold(
            select_query.add_traceparent(ctx.traceparent),
            |query, field| match truncation_of(truncate, &field) {
                Some(unit) => query.group_by(truncated(&field, unit, ctx)),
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

fn truncation_of(truncate: &[(ScalarFieldRef, DateTruncUnit)], field: &ScalarFieldRef) -> Option<DateTruncUnit> {
    truncate
        .iter()
        .find(|(candidate, _)| candidate == field)
        .map(|(_, unit)| *unit)
}

/// Prisma Lossless fork (H-3): `date_trunc(unit, column)`; for `timestamptz` in UTC
/// (`date_trunc(unit, column, 'UTC')`), so buckets match Prisma's UTC `timestamp` columns.
fn truncated(field: &ScalarFieldRef, unit: DateTruncUnit, ctx: &Context<'_>) -> Expression<'static> {
    let timestamptz = field.native_type().is_some_and(|nt| nt.name() == "Timestamptz");
    date_trunc(field.as_column(ctx), unit.as_str(), timestamptz)
}

/// The grouped query's select with its filter, `OFFSET`, `LIMIT` and `ORDER BY`, where an ordering by
/// a truncated field sorts by its bucket. The order definitions align with `args.order_by`.
fn truncated_group_by_select(
    model: &Model,
    args: QueryArguments,
    truncate: &[(ScalarFieldRef, DateTruncUnit)],
    ctx: &Context<'_>,
) -> Select<'static> {
    let limit = if args.ignore_take { None } else { args.take.abs() };
    let skip = if args.ignore_skip { 0 } else { args.skip.unwrap_or(0) };
    let UnorderedSelect { select, order_by, .. } = unordered_select(&args, model, &[], ctx);

    let select =
        args.order_by
            .iter()
            .zip(order_by)
            .fold(select.offset(skip as usize), |select, (ordering, definition)| {
                let truncated_field = match ordering {
                    OrderBy::Scalar(o) if o.path.is_empty() => {
                        truncation_of(truncate, &o.field).map(|unit| (&o.field, unit))
                    }
                    _ => None,
                };
                match truncated_field {
                    Some((field, unit)) => {
                        select.order_by((truncated(field, unit, ctx), definition.order_definition.1))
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
        AggregationSelection::Field(field) => {
            select.column(field.as_column_with_style(ctx, col_style).set_is_selected(true))
        }

        AggregationSelection::Count { .. } => selection.identifiers().fold(select, |select, next_field| {
            let expr = match next_field.field {
                SelectionField::All => asterisk(),
                SelectionField::Scalar(field) => field.as_column_with_style(ctx, col_style).into(),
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
        })
        .unique_by(|field| field.db_name().to_owned())
        .collect();

    fields.as_columns(ctx).collect()
}
