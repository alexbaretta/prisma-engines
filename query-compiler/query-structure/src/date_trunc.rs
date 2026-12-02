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
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GroupByTransform {
    /// H-3 (`truncate`): by the bucket `date_trunc(unit, column)`.
    Truncate(DateTruncUnit),
    /// H-7 (`unnest: { field: true }`): by each element of the JSON array.
    Unnest,
    /// H-12 P2 (`unnest: { field: { path, where? } }`): by the text of each string element of the JSON
    /// array at `path`, filtered and sorted in byte order.
    UnnestStrings(UnnestStrings),
}

/// Prisma Lossless fork (H-12 P2): the strings of the JSON array at `path`; a non-string element
/// fails the statement.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnnestStrings {
    pub path: Vec<String>,
    /// Only the elements starting with this prefix.
    pub starts_with: Option<String>,
    /// Only the elements after this one in byte order (a cursor).
    pub gt: Option<String>,
}

impl GroupByTransform {
    /// Whether the field's rows are multiplied by its array's elements (a lateral join).
    pub fn is_unnest(&self) -> bool {
        matches!(self, GroupByTransform::Unnest | GroupByTransform::UnnestStrings(_))
    }
}
