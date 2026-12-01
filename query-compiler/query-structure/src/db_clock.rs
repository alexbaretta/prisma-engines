use prisma_value::PrismaValue;

/// Prisma Lossless fork (feature A): the database server's clock when the statement runs
/// (`clock_timestamp()` on PostgreSQL), optionally shifted by a number of seconds.
///
/// It is never evaluated in the client: the query builder renders it as SQL. A bare clock has no
/// offset at all (not a zero offset), so it renders without an interval even when the offset of an
/// offset clock is a placeholder whose value the compiler cannot see.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DbClock {
    /// Signed offset in seconds: a `Float` (decimal) value or a `Placeholder` bound at execution.
    offset_seconds: Option<PrismaValue>,
}

impl DbClock {
    /// The clock itself, without an offset.
    pub fn bare() -> Self {
        Self { offset_seconds: None }
    }

    /// The clock shifted by `offset_seconds` (a decimal value or a placeholder).
    pub fn with_offset(offset_seconds: PrismaValue) -> Self {
        Self {
            offset_seconds: Some(offset_seconds),
        }
    }

    pub fn offset_seconds(&self) -> Option<&PrismaValue> {
        self.offset_seconds.as_ref()
    }
}
