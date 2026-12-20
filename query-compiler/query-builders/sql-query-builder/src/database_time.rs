//! Prisma Lossless fork (feature A): rendering the database clock.

use crate::{convert, value::Placeholder};
use prisma_value::{Placeholder as PrismaValuePlaceholder, PrismaValue};
use psl::datamodel_connector::Flavour;
use quaint::ast::{Expression, Value, db_clock, db_transaction_time};
use query_structure::{DbClock, DbClockInstant, ScalarField, TypeIdentifier};

/// The database time compared with or written to `field` (`now()` for the transaction instant, the
/// statement clock `clock_timestamp()` for the statement instant): bare for a `timestamptz`
/// column, and as UTC wall-clock time (`AT TIME ZONE 'UTC'`) for Prisma's `timestamp`
/// columns (and `date`), which hold UTC without a time zone. The offsets are applied first, months
/// before seconds.
pub(crate) fn db_clock_for_field(field: &ScalarField, clock: DbClock) -> Expression<'static> {
    let timestamptz = field.native_type().is_some_and(|nt| nt.name() == "Timestamptz");
    db_clock_expression(clock, !timestamptz)
}

/// Prisma Lossless fork (H-9): on PostgreSQL, the `now()` value generator of `@default(now())` and
/// `@updatedAt` is the database's transaction time, rendered for `field` (`now()` for `timestamptz`,
/// UTC wall-clock time for Prisma's `timestamp` columns and `date`/`time`); `None` for any other
/// value or connector, which keep the client-generated value.
pub(crate) fn db_now_for_field(field: &ScalarField, value: &PrismaValue) -> Option<Expression<'static>> {
    let postgres = field.dm.schema.connector.flavour() == Flavour::Postgres;
    match value {
        PrismaValue::GeneratorCall { name, .. } if postgres && name == "now" => {
            let timestamptz = field.native_type().is_some_and(|nt| nt.name() == "Timestamptz");
            Some(db_transaction_time(None, None, !timestamptz))
        }
        _ => None,
    }
}

/// The clock as an absolute instant (`timestamptz`), e.g. to compare JSON text cast to `timestamptz`.
pub(crate) fn db_clock_instant(clock: DbClock) -> Expression<'static> {
    db_clock_expression(clock, false)
}

fn db_clock_expression(clock: DbClock, at_utc: bool) -> Expression<'static> {
    let offset_seconds = clock.offset_seconds().cloned().map(|offset| -> Expression<'static> {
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
    let offset_months = clock.offset_months().cloned().map(|offset| -> Expression<'static> {
        match offset {
            PrismaValue::Int(months) => {
                Value::int32(i32::try_from(months).expect("the query compiler only accepts a 32-bit months offset"))
                    .into()
            }
            PrismaValue::Placeholder(PrismaValuePlaceholder { name, .. }) => Value::opaque(
                Placeholder::new(name),
                convert::type_identifier_to_opaque_type(&TypeIdentifier::Int),
            )
            .into(),
            other => unreachable!("the query compiler only accepts an integer months offset, found {other:?}"),
        }
    });

    match clock.instant() {
        DbClockInstant::Transaction => db_transaction_time(offset_seconds, offset_months, at_utc),
        DbClockInstant::Statement => db_clock(offset_seconds, offset_months, at_utc),
    }
}
