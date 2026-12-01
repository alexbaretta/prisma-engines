//! Prisma Lossless fork (feature A): reading the database clock from parsed input.

use crate::{ParsedInputMap, ParsedInputValue, QueryGraphBuilderError, QueryGraphBuilderResult};
use psl::datamodel_connector::Flavour;
use query_structure::{DbClock, PrismaValue, ScalarFieldRef};
use schema::{ObjectTag, constants::db_clock};
use std::convert::TryInto;

/// Whether `input` is the database clock (the query schema tags its input object).
pub(crate) fn is_db_clock(input: &ParsedInputValue<'_>) -> bool {
    matches!(input, ParsedInputValue::Map(map) if matches!(map.tag, Some(ObjectTag::DbClock)))
}

/// Reads the clock compared with or written to `field`. Fails on any connector but PostgreSQL:
/// only there does `clock_timestamp()` give the time at statement execution.
pub(crate) fn parse_db_clock(field: &ScalarFieldRef, mut map: ParsedInputMap<'_>) -> QueryGraphBuilderResult<DbClock> {
    let connector = &field.dm.schema.connector;
    if connector.flavour() != Flavour::Postgres {
        return Err(QueryGraphBuilderError::InputError(format!(
            "The database clock (`Prisma.dbClock()`) is supported only on PostgreSQL, not on {}.",
            connector.name()
        )));
    }

    // A time of day has no comparison with a timestamp in PostgreSQL.
    if let Some(native_type) = field.native_type().filter(|nt| matches!(nt.name(), "Time" | "Timetz")) {
        return Err(QueryGraphBuilderError::InputError(format!(
            "The database clock (`Prisma.dbClock()`) cannot be used with the `@db.{}` field `{}`.",
            native_type.name(),
            field.name()
        )));
    }

    match map.swap_remove(db_clock::OFFSET_SECONDS) {
        None => Ok(DbClock::bare()),
        Some(offset) => {
            let offset: PrismaValue = offset.try_into()?;
            match offset {
                PrismaValue::Float(_) | PrismaValue::Placeholder(_) => Ok(DbClock::with_offset(offset)),
                other => Err(QueryGraphBuilderError::InputError(format!(
                    "The database clock offset must be a number of seconds, found {other:?}."
                ))),
            }
        }
    }
}
