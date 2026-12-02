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
