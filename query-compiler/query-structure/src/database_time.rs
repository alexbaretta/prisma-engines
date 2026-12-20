use prisma_value::PrismaValue;

/// Prisma Lossless fork (feature A, H-13): a database time, never evaluated in the client: the
/// query builder renders it as SQL. It reads one of two instants (see [`DbClockInstant`]),
/// optionally shifted by a number of calendar months and then by a number of seconds (raw SQL
/// sweep, I-2: months always apply first, because interval arithmetic does not commute).
///
/// A missing offset is absent (not zero), so it renders without an interval even when another
/// time's offset is a placeholder whose value the compiler cannot see.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DbClock {
    instant: DbClockInstant,
    /// Signed offset in seconds: a `Float` (decimal) value or a `Placeholder` bound at execution.
    offset_seconds: Option<PrismaValue>,
    /// Signed offset in calendar months: an `Int` value or a `Placeholder` bound at execution.
    offset_months: Option<PrismaValue>,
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
    /// The instant shifted by `offset_months` (an integer or a placeholder) and then by
    /// `offset_seconds` (a decimal or a placeholder), each when given.
    pub fn new(
        instant: DbClockInstant,
        offset_seconds: Option<PrismaValue>,
        offset_months: Option<PrismaValue>,
    ) -> Self {
        Self {
            instant,
            offset_seconds,
            offset_months,
        }
    }

    pub fn instant(&self) -> DbClockInstant {
        self.instant
    }

    pub fn offset_seconds(&self) -> Option<&PrismaValue> {
        self.offset_seconds.as_ref()
    }

    pub fn offset_months(&self) -> Option<&PrismaValue> {
        self.offset_months.as_ref()
    }
}
