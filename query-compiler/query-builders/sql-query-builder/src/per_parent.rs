//! Prisma Lossless fork (feature B): nested to-many pagination per parent, in SQL.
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
                .expect("a one-to-many relation has at least one linking field");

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
/// columns, the columns the window needs, and the row number per parent.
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

    let primary_key = model.primary_identifier();
    let tiebreak_fields = primary_key_tiebreak(args);
    let tiebreak = tiebreak_fields
        .iter()
        .map(|sf| {
            let column = sf.as_column(ctx);
            if reversed { column.descend() } else { column.ascend() }
        })
        .collect_vec();

    let row_number = partition_by.iter().fold(
        tiebreak.into_iter().fold(
            order_by
                .iter()
                .fold(row_number(), |rn, o| rn.order_by(o.order_definition.clone())),
            |rn, definition| rn.order_by(definition),
        ),
        |rn, fk| rn.partition_by(fk.as_column(ctx)),
    );

    let selected = ModelProjection::from(selected_fields);
    let selected_names: Vec<String> = selected_fields.scalars().map(|sf| sf.db_name().to_owned()).collect();

    // Columns the window needs but the caller did not select: the parent link, the primary key and
    // the cursor's fields. They are not marked as selected, so they are never cast.
    let needed = partition_by
        .iter()
        .cloned()
        .chain(primary_key.scalars().cloned())
        .chain(cursor.into_iter().flat_map(|c| {
            c.pairs()
                .filter_map(|(field, _)| field.as_scalar().cloned())
                .collect_vec()
        }))
        .filter(|sf| !selected_names.iter().any(|name| name == sf.db_name()))
        .unique_by(|sf| sf.db_name().to_owned())
        .collect_vec();

    let select = selected
        .as_columns(ctx)
        .mark_all_selected()
        .chain(needed.iter().map(|sf| sf.as_column(ctx)))
        .fold(select, |select, column| select.column(column));

    aggregation_columns
        .into_iter()
        .fold(select, |select, column| select.value(column))
        .value(Function::from(row_number).alias(ROW_NUMBER))
}
