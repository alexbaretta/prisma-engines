use prisma_value::PrismaValue;

/// Prisma Lossless fork (feature A, H-13): a database time, never evaluated in the client: the
/// query builder renders it as SQL. It reads one of two instants (see [`DbClockInstant`]),
/// optionally shifted by a number of seconds.
///
/// A bare time has no offset at all (not a zero offset), so it renders without an interval even
/// when the offset of an offset time is a placeholder whose value the compiler cannot see.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DbClock {
    instant: DbClockInstant,
    /// Signed offset in seconds: a `Float` (decimal) value or a `Placeholder` bound at execution.
    offset_seconds: Option<PrismaValue>,
}

/// The instant a [`DbClock`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DbClockInstant {
    /// `Prisma.transactionTime()`: PostgreSQL `now()`, fixed when the transaction starts.
    Transaction,
    /// `Prisma.statementTime()`: PostgreSQL `clock_timestamp()` read once when the statement
    /// executes, the same instant everywhere in the statement.
    Statement,
}

impl DbClock {
    /// The instant itself, without an offset.
    pub fn bare(instant: DbClockInstant) -> Self {
        Self {
            instant,
            offset_seconds: None,
        }
    }

    /// The instant shifted by `offset_seconds` (a decimal value or a placeholder).
    pub fn with_offset(instant: DbClockInstant, offset_seconds: PrismaValue) -> Self {
        Self {
            instant,
            offset_seconds: Some(offset_seconds),
        }
    }

    pub fn instant(&self) -> DbClockInstant {
        self.instant
    }

    pub fn offset_seconds(&self) -> Option<&PrismaValue> {
        self.offset_seconds.as_ref()
    }
}
