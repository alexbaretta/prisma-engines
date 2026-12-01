//! Prisma Lossless fork (feature A): rendering the database clock.

use crate::{convert, value::Placeholder};
use prisma_value::{Placeholder as PrismaValuePlaceholder, PrismaValue};
use quaint::ast::{Expression, Value, db_clock};
use query_structure::{DbClock, ScalarField, TypeIdentifier};

/// The clock compared with or written to `field`: bare `clock_timestamp()` for a `timestamptz`
/// column, and the clock as UTC wall-clock time (`AT TIME ZONE 'UTC'`) for Prisma's `timestamp`
/// columns (and `date`), which hold UTC without a time zone. The offset is applied first.
pub(crate) fn db_clock_for_field(field: &ScalarField, clock: DbClock) -> Expression<'static> {
    let timestamptz = field.native_type().is_some_and(|nt| nt.name() == "Timestamptz");
    db_clock_expression(clock, !timestamptz)
}

/// The clock as an absolute instant (`timestamptz`), e.g. to compare JSON text cast to `timestamptz`.
pub(crate) fn db_clock_instant(clock: DbClock) -> Expression<'static> {
    db_clock_expression(clock, false)
}

fn db_clock_expression(clock: DbClock, at_utc: bool) -> Expression<'static> {
    let offset = clock.offset_seconds().cloned().map(|offset| -> Expression<'static> {
        match offset {
            PrismaValue::Float(seconds) => Value::numeric(seconds).into(),
            PrismaValue::Placeholder(PrismaValuePlaceholder { name, .. }) => Value::opaque(
                Placeholder::new(name),
                convert::type_identifier_to_opaque_type(&TypeIdentifier::Decimal),
            )
            .into(),
            other => unreachable!("the query compiler only accepts a decimal clock offset, found {other:?}"),
        }
    });

    db_clock(offset, at_utc)
}
