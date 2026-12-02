//! Prisma Lossless fork (H-3): the units `groupBy`'s `truncate` argument truncates `DateTime`
//! fields to, as PostgreSQL's `date_trunc` names them.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DateTruncUnit {
    Second,
    Minute,
    Hour,
    Day,
    Week,
    Month,
    Quarter,
    Year,
}

impl DateTruncUnit {
    pub const ALL: [DateTruncUnit; 8] = [
        Self::Second,
        Self::Minute,
        Self::Hour,
        Self::Day,
        Self::Week,
        Self::Month,
        Self::Quarter,
        Self::Year,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Second => "second",
            Self::Minute => "minute",
            Self::Hour => "hour",
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
            Self::Quarter => "quarter",
            Self::Year => "year",
        }
    }

    pub fn parse(unit: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|candidate| candidate.as_str() == unit)
    }
}

/// Prisma Lossless fork: how a `by` field of a `groupBy` is grouped, when not by its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GroupByTransform {
    /// H-3 (`truncate`): by the bucket `date_trunc(unit, column)`.
    Truncate(DateTruncUnit),
    /// H-7 (`unnest`): by each element of the JSON array.
    Unnest,
}
