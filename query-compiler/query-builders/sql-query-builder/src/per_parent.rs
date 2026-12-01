//! Prisma Lossless fork (features B and C): pagination and `distinct` per parent, in SQL.
//!
//! The children of several parents are paginated per parent with a window, so the database
//! returns exactly the rows Prisma's in-memory pagination would keep:
//!
//! ```sql
//! SELECT w.<columns> FROM (
//!   SELECT <columns>, ROW_NUMBER() OVER (PARTITION BY <fk> ORDER BY <order>, <pk>) AS rn
//!   FROM <table and joins> WHERE <filter AND parent link AND cursor condition>
//! ) AS w
//! [INNER JOIN (SELECT <fk>, rn FROM (<same subquery>) AS cw WHERE <cursor row>) AS c ON w.<fk> = c.<fk>]
//! WHERE w.rn > skip AND w.rn <= skip + take            -- without a cursor
//!       w.rn >= c.rn + skip AND w.rn < c.rn + skip + take -- with a cursor
//! ORDER BY w.<fk>, w.rn
//! ```
//!
//! The ordering is the query's own (already reversed for a negative `take`) with the full primary
//! key as the final tiebreak, so ties are deterministic; the outer `ORDER BY` restores the requested
//! order for a negative `take`. A parent without the cursor row gets no rows, as in memory.
//!
//! With a `distinct` (feature C) the window numbers the rows of a `DISTINCT ON` level, which keeps
//! the first row per parent and distinct key in that same ordering, after the cursor condition and
//! before the cursor position, `skip` and `take`, as in memory:
//!
//! ```sql
//! SELECT d.*, ROW_NUMBER() OVER (PARTITION BY d.<fk> ORDER BY d.o0, ..., d.<pk>) AS rn FROM (
//!   SELECT DISTINCT ON (<fk>, <distinct>) <columns>, <order expressions> AS o0, ...
//!   FROM ... WHERE ... ORDER BY <fk>, <distinct>, <order>, <pk>
//! ) AS d
//! ```
//!
//! A top-level `distinct` read is the same query without a parent link: one window, never split
//! into batches.

use itertools::Itertools;
use quaint::ast::*;
use query_structure::*;

use crate::{
    context::Context,
    model_extensions::{AsColumn, AsColumns, ScalarFieldExt},
    ordering::primary_key_tiebreak,
    read::{UnorderedSelect, unordered_select},
};

const ROW_NUMBER: &str = "__prisma_rn";
const WINDOW: &str = "__prisma_w";
const CURSOR_WINDOW: &str = "__prisma_cw";
const CURSOR: &str = "__prisma_c";
const DISTINCT: &str = "__prisma_d";
const ORDER_COLUMN: &str = "__prisma_o";

pub(crate) fn get_records_per_parent(
    model: &Model,
    selected_fields: &FieldSelection,
    args: QueryArguments,
    partition_by: &[ScalarField],
    ctx: &Context<'_>,
) -> Select<'static> {
    let reversed = args.take.is_reversed();
    let skip = args.skip.unwrap_or(0);
    let take = args.take.abs();
    let cursor = args.cursor.clone();

    let inner = window_select(
        model,
        selected_fields,
        &args,
        partition_by,
        cursor.as_ref(),
        reversed,
        ctx,
    );

    let window_col = |name: &str| -> Column<'static> { Column::from((WINDOW, name.to_owned())) };
    let row_number = window_col(ROW_NUMBER);

    let outer = selected_fields
        .scalars()
        .map(|sf| sf.db_name().to_owned())
        .chain(selected_fields.virtuals().map(|vs| vs.db_alias()))
        .unique()
        .fold(
            Select::from_table(Table::from(inner.clone()).alias(WINDOW)),
            |select, name| select.column(Column::from((WINDOW, name))),
        );

    let int = |n: i64| -> Expression<'static> { Value::int64(n).into() };

    let (outer, lower, upper) = match &cursor {
        None => {
            let lower: Expression<'static> = row_number.clone().greater_than(int(skip)).into();
            let upper = take
                .map(|take| -> Expression<'static> { row_number.clone().less_than_or_equals(int(skip + take)).into() });
            (outer, lower, upper)
        }
        Some(cursor) => {
            let cursor_window = cursor
                .pairs()
                .fold(
                    partition_by.iter().fold(
                        Select::from_table(Table::from(inner).alias(CURSOR_WINDOW)),
                        |select, fk| select.column(Column::from((CURSOR_WINDOW, fk.db_name().to_owned()))),
                    ),
                    |select, (field, value)| {
                        let sf = field.as_scalar().expect("a cursor selects scalar fields");
                        select.and_where(
                            Column::from((CURSOR_WINDOW, sf.db_name().to_owned())).equals(sf.value(value.clone(), ctx)),
                        )
                    },
                )
                .column(Column::from((CURSOR_WINDOW, ROW_NUMBER)));

            let on = partition_by
                .iter()
                .map(|fk| {
                    window_col(fk.db_name())
                        .equals(Column::from((CURSOR, fk.db_name().to_owned())))
                        .into()
                })
                .reduce(|a: ConditionTree<'static>, b| a.and(b))
                // A top-level read (feature C) has one window: the cursor row is matched on its own.
                .unwrap_or(ConditionTree::NoCondition);

            let outer = outer.inner_join(Table::from(cursor_window).alias(CURSOR).on(on));
            let cursor_row: Expression<'static> = Column::from((CURSOR, ROW_NUMBER)).into();
            let lower: Expression<'static> = row_number
                .clone()
                .greater_than_or_equals(cursor_row.clone() + int(skip))
                .into();
            let upper = take.map(|take| -> Expression<'static> {
                row_number
                    .clone()
                    .less_than(cursor_row.clone() + int(skip + take))
                    .into()
            });
            (outer, lower, upper)
        }
    };

    let conditions = match upper {
        Some(upper) => ConditionTree::single(lower).and(upper),
        None => ConditionTree::single(lower),
    };

    let outer = partition_by.iter().fold(outer.so_that(conditions), |select, fk| {
        select.order_by(window_col(fk.db_name()).ascend())
    });

    // The window counts in the (possibly reversed) query order; a negative `take` reads it backwards.
    if reversed {
        outer.order_by(row_number.descend())
    } else {
        outer.order_by(row_number.ascend())
    }
}

/// The query's own `SELECT` (joins, filter, parent link, cursor condition) with the requested
/// columns, the columns the window needs, and the row number per parent. With a `distinct`, the
/// window numbers the rows the `DISTINCT ON` level keeps.
fn window_select(
    model: &Model,
    selected_fields: &FieldSelection,
    args: &QueryArguments,
    partition_by: &[ScalarField],
    cursor: Option<&SelectionResult>,
    reversed: bool,
    ctx: &Context<'_>,
) -> Select<'static> {
    let UnorderedSelect {
        select,
        order_by,
        aggregation_columns,
    } = unordered_select(args, model, selected_fields.virtuals(), ctx);

    let tiebreak = primary_key_tiebreak(args);
    let direction = |column: Column<'static>| -> OrderDefinition<'static> {
        if reversed { column.descend() } else { column.ascend() }
    };

    let select = with_window_columns(select, model, selected_fields, partition_by, cursor, ctx);
    let select = aggregation_columns
        .into_iter()
        .fold(select, |select, column| select.value(column));

    let Some(distinct) = &args.distinct else {
        let row_number = numbered(
            order_by
                .iter()
                .map(|o| o.order_definition.clone())
                .chain(tiebreak.iter().map(|sf| direction(sf.as_column(ctx))))
                .collect(),
            partition_by.iter().map(|fk| fk.as_column(ctx)).collect(),
        );
        return select.value(Function::from(row_number).alias(ROW_NUMBER));
    };

    // Feature C: one row per parent and distinct key, the first in the query order (primary key
    // last). `DISTINCT ON` needs its keys first in `ORDER BY`, so the query order is projected as
    // columns and applied again by the window above.
    let keys = partition_by
        .iter()
        .chain(distinct.scalars())
        .map(|sf| sf.as_column(ctx))
        .collect_vec();

    let order_alias = |i: usize| format!("{ORDER_COLUMN}{i}");
    let distinct_select = order_by
        .iter()
        .enumerate()
        // The ordering's own expression (e.g. `COALESCE(<count>, 0)`), not the bare order column.
        .fold(select, |select, (i, o)| {
            select.value(o.order_definition.0.clone().alias(order_alias(i)))
        })
        .distinct_on(keys.iter().cloned().map(Expression::from).collect());

    let distinct_select = keys
        .into_iter()
        .map(|key| key.ascend())
        .chain(order_by.iter().map(|o| o.order_definition.clone()))
        .chain(tiebreak.iter().map(|sf| direction(sf.as_column(ctx))))
        .fold(distinct_select, |select, definition| select.order_by(definition));

    let distinct_col = |name: String| -> Column<'static> { Column::from((DISTINCT, name)) };
    let row_number = numbered(
        order_by
            .iter()
            .enumerate()
            .map(|(i, o)| -> OrderDefinition<'static> { (distinct_col(order_alias(i)).into(), o.order_definition.1) })
            .chain(
                tiebreak
                    .iter()
                    .map(|sf| direction(distinct_col(sf.db_name().to_owned()))),
            )
            .collect(),
        partition_by
            .iter()
            .map(|fk| distinct_col(fk.db_name().to_owned()))
            .collect(),
    );

    Select::from_table(Table::from(distinct_select).alias(DISTINCT))
        .value(Table::from(DISTINCT).asterisk())
        .value(Function::from(row_number).alias(ROW_NUMBER))
}

/// `ROW_NUMBER() OVER (PARTITION BY <partition> ORDER BY <order>)`.
fn numbered(order: Vec<OrderDefinition<'static>>, partition: Vec<Column<'static>>) -> RowNumber<'static> {
    let row_number = order
        .into_iter()
        .fold(row_number(), |rn, definition| rn.order_by(definition));
    partition
        .into_iter()
        .fold(row_number, |rn, column| rn.partition_by(column))
}

/// The requested columns, plus the columns the window needs but the caller did not select: the
/// parent link, the primary key and the cursor's fields. Those are not marked as selected, so they
/// are never cast.
fn with_window_columns(
    select: Select<'static>,
    model: &Model,
    selected_fields: &FieldSelection,
    partition_by: &[ScalarField],
    cursor: Option<&SelectionResult>,
    ctx: &Context<'_>,
) -> Select<'static> {
    let selected = ModelProjection::from(selected_fields);
    let selected_names: Vec<String> = selected_fields.scalars().map(|sf| sf.db_name().to_owned()).collect();

    let needed = partition_by
        .iter()
        .cloned()
        .chain(model.primary_identifier().scalars().cloned())
        .chain(cursor.into_iter().flat_map(|c| {
            c.pairs()
                .filter_map(|(field, _)| field.as_scalar().cloned())
                .collect_vec()
        }))
        .filter(|sf| !selected_names.iter().any(|name| name == sf.db_name()))
        .unique_by(|sf| sf.db_name().to_owned())
        .collect_vec();

    selected
        .as_columns(ctx)
        .mark_all_selected()
        .chain(needed.iter().map(|sf| sf.as_column(ctx)))
        .fold(select, |select, column| select.column(column))
}
