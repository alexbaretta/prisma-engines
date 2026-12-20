//! Prisma Lossless fork (feature A, H-13): reading a database time from parsed input.

use crate::{ParsedInputMap, ParsedInputValue, QueryGraphBuilderError, QueryGraphBuilderResult};
use psl::datamodel_connector::Flavour;
use query_structure::{DbClock, DbClockInstant, PrismaValue, ScalarFieldRef};
use schema::{ObjectTag, constants::db_clock};

/// Whether `input` is the database clock (the query schema tags its input object).
pub(crate) fn is_db_clock(input: &ParsedInputValue<'_>) -> bool {
    matches!(input, ParsedInputValue::Map(map) if matches!(map.tag, Some(ObjectTag::DbClock)))
}

/// Reads the database time compared with or written to `field`. Fails on any connector but
/// PostgreSQL, and on a missing or unknown instant (there is no default instant).
pub(crate) fn parse_db_clock(field: &ScalarFieldRef, mut map: ParsedInputMap<'_>) -> QueryGraphBuilderResult<DbClock> {
    let instant = parse_instant(&mut map)?;
    let api = api_name(instant);

    let connector = &field.dm.schema.connector;
    if connector.flavour() != Flavour::Postgres {
        return Err(QueryGraphBuilderError::InputError(format!(
            "`{api}` is supported only on PostgreSQL, not on {}.",
            connector.name()
        )));
    }

    // A time of day has no comparison with a timestamp in PostgreSQL.
    if let Some(native_type) = field.native_type().filter(|nt| matches!(nt.name(), "Time" | "Timetz")) {
        return Err(QueryGraphBuilderError::InputError(format!(
            "`{api}` cannot be used with the `@db.{}` field `{}`.",
            native_type.name(),
            field.name()
        )));
    }

    let offset_seconds = match map.swap_remove(db_clock::OFFSET_SECONDS) {
        None => None,
        Some(offset) => match PrismaValue::try_from(offset)? {
            offset @ (PrismaValue::Float(_) | PrismaValue::Placeholder(_)) => Some(offset),
            other => {
                return Err(QueryGraphBuilderError::InputError(format!(
                    "The offset of `{api}` must be a number of seconds, found {other:?}."
                )));
            }
        },
    };
    // Raw SQL sweep (I-2): PostgreSQL's `make_interval` takes the months as an `integer`.
    let offset_months = match map.swap_remove(db_clock::OFFSET_MONTHS) {
        None => None,
        Some(offset) => match PrismaValue::try_from(offset)? {
            PrismaValue::Int(months) if i32::try_from(months).is_ok() => Some(PrismaValue::Int(months)),
            offset @ PrismaValue::Placeholder(_) => Some(offset),
            other => {
                return Err(QueryGraphBuilderError::InputError(format!(
                    "The months offset of `{api}` must be a 32-bit integer, found {other:?}."
                )));
            }
        },
    };
    Ok(DbClock::new(instant, offset_seconds, offset_months))
}

fn parse_instant(map: &mut ParsedInputMap<'_>) -> QueryGraphBuilderResult<DbClockInstant> {
    let instant = match map.swap_remove(db_clock::INSTANT) {
        Some(value) => match PrismaValue::try_from(value)? {
            PrismaValue::String(instant) => instant,
            other => {
                return Err(QueryGraphBuilderError::InputError(format!(
                    "The instant of a database time must be a string, found {other:?}."
                )));
            }
        },
        None => {
            return Err(QueryGraphBuilderError::InputError(
                "A database time must name its instant (`transaction` or `statement`).".to_owned(),
            ));
        }
    };
    match instant.as_str() {
        db_clock::INSTANT_TRANSACTION => Ok(DbClockInstant::Transaction),
        db_clock::INSTANT_STATEMENT => Ok(DbClockInstant::Statement),
        other => Err(QueryGraphBuilderError::InputError(format!(
            "Unknown database time instant `{other}`: expected `transaction` or `statement`."
        ))),
    }
}

/// The client API that creates a database time of `instant`, for error messages.
fn api_name(instant: DbClockInstant) -> &'static str {
    match instant {
        DbClockInstant::Transaction => "Prisma.transactionTime()",
        DbClockInstant::Statement => "Prisma.statementTime()",
    }
}
