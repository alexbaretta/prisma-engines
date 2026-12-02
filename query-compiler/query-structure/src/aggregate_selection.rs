use std::{borrow::Cow, slice};

use itertools::Either;
use psl::schema_ast::ast::FieldArity;

use crate::{Filter, InternalDataModelRef, ScalarFieldRef, Type, TypeIdentifier, Zipper};

/// Selections for aggregation queries.
#[derive(Debug, Clone)]
pub enum AggregationSelection {
    /// Single field selector. Only valid in the context of group by statements.
    Field(ScalarFieldRef),

    /// Counts records of the model that match the query.
    /// `all` indicates that an all-records selection has been made (e.g. SQL *).
    /// `fields` are specific fields to count on. By convention, if `all` is set,
    /// it will always be the last of the count results.
    Count {
        all: Option<CountAllAggregationSelection>,
        fields: Vec<ScalarFieldRef>,
    },

    /// Compute average for each field contained.
    Average(Vec<ScalarFieldRef>),

    /// Compute sum for each field contained.
    Sum(Vec<ScalarFieldRef>),

    /// Compute mininum for each field contained.
    Min(Vec<ScalarFieldRef>),

    /// Compute maximum for each field contained.
    Max(Vec<ScalarFieldRef>),

    /// Prisma Lossless fork (H-4): the number of elements of each `Json` field's array, summed over
    /// the rows (0 for no rows; a value that is not an array counts 0).
    ElementCount(Vec<ScalarFieldRef>),

    /// Prisma Lossless fork (H-4): the exact (`numeric`) sum of each `Json` field's array elements, or
    /// of the value at `element_paths[i]` inside each element, summed over the rows. `fields` and
    /// `element_paths` align (an empty path sums the elements themselves).
    ElementSum {
        fields: Vec<ScalarFieldRef>,
        element_paths: Vec<Vec<String>>,
    },

    /// Prisma Lossless fork (H-12 P1): the `_metrics` tuple, one value per entry of the `metrics`
    /// argument, each with its own `FILTER` condition (PostgreSQL only). Empty until the argument is
    /// applied.
    Metrics {
        metrics: Vec<Metric>,
        dm: InternalDataModelRef,
    },
}

/// Prisma Lossless fork (H-12 P1): one entry of `_metrics`.
#[derive(Debug, Clone)]
pub struct Metric {
    /// The metric's index in `metrics`, as text: its column alias suffix.
    pub position: String,
    pub kind: MetricKind,
    /// The metric's own condition (`FILTER (WHERE ...)`), on top of the statement's `where`.
    pub filter: Option<Filter>,
}

/// Prisma Lossless fork (H-12 P1): what a [`Metric`] computes.
#[derive(Debug, Clone)]
pub enum MetricKind {
    /// The number of matching rows (`bigint`, never null).
    Count,
    /// The exact (`numeric`) sum of an `Int`, `BigInt` or `Decimal` field, or of the scalar JSON value
    /// at `json_path` of a `Json` field; null when no row contributes.
    Sum {
        field: ScalarFieldRef,
        json_path: Option<Vec<String>>,
    },
    /// Per row, the exact sum of the value at `value_path` over the elements of the JSON array at
    /// `array_path` of a `Json` field (only the elements matching `element_match`), summed over the
    /// rows; null when no row contributes.
    ElementSum {
        field: ScalarFieldRef,
        array_path: Vec<String>,
        value_path: Vec<String>,
        element_match: Option<MetricElementMatch>,
    },
}

/// Prisma Lossless fork (H-12 P1): the array elements whose text at `value_path` is in `values`.
#[derive(Debug, Clone)]
pub struct MetricElementMatch {
    pub value_path: Vec<String>,
    pub values: Vec<String>,
}

impl MetricKind {
    /// The type of the metric's value: `BigInt` for a count, `Decimal` for the sums.
    pub fn type_identifier(&self) -> TypeIdentifier {
        match self {
            MetricKind::Count => TypeIdentifier::BigInt,
            MetricKind::Sum { .. } | MetricKind::ElementSum { .. } => TypeIdentifier::Decimal,
        }
    }

    /// A count is never null; a sum is null when no row contributes.
    pub fn arity(&self) -> FieldArity {
        match self {
            MetricKind::Count => FieldArity::Required,
            MetricKind::Sum { .. } | MetricKind::ElementSum { .. } => FieldArity::Optional,
        }
    }
}

impl AggregationSelection {
    /// Returns (field_db_name, TypeIdentifier, FieldArity)
    pub fn identifiers(&self) -> impl Iterator<Item = SelectionIdentifier<'_>> {
        match self {
            AggregationSelection::Field(field) => {
                Either::Left(self.map_field_types(slice::from_ref(field), |t| t, |a| a))
            }
            AggregationSelection::Sum(fields) => {
                Either::Left(self.map_field_types(fields, |t| t, |_| FieldArity::Required))
            }
            AggregationSelection::Min(fields) => {
                Either::Left(self.map_field_types(fields, |t| t, |_| FieldArity::Required))
            }
            AggregationSelection::Max(fields) => {
                Either::Left(self.map_field_types(fields, |t| t, |_| FieldArity::Required))
            }
            AggregationSelection::ElementCount(fields) => {
                Either::Left(self.map_field_types(fields, |_| TypeIdentifier::Int, |_| FieldArity::Required))
            }
            AggregationSelection::ElementSum { fields, .. } => {
                Either::Left(self.map_field_types(fields, |_| TypeIdentifier::Decimal, |_| FieldArity::Required))
            }

            AggregationSelection::Average(fields) => Either::Left(self.map_field_types(
                fields,
                |t| match t {
                    TypeIdentifier::Decimal => TypeIdentifier::Decimal,
                    _ => TypeIdentifier::Float,
                },
                |_| FieldArity::Required,
            )),

            AggregationSelection::Count { all, fields } => Either::Right(Either::Left(
                self.map_field_types(fields, |_| TypeIdentifier::Int, |_| FieldArity::Required)
                    .chain(all.iter().map(|all| SelectionIdentifier {
                        field: SelectionField::All,
                        aggregation_name: self.aggregation_name(),
                        typ: all.r#type(),
                        arity: all.arity(),
                    })),
            )),

            AggregationSelection::Metrics { metrics, dm } => {
                Either::Right(Either::Right(metrics.iter().map(|metric| SelectionIdentifier {
                    field: SelectionField::Metric(metric),
                    aggregation_name: self.aggregation_name(),
                    typ: dm.clone().zip(metric.kind.type_identifier()),
                    arity: metric.kind.arity(),
                })))
            }
        }
    }

    pub fn aggregation_name(&self) -> Option<&'static str> {
        match self {
            AggregationSelection::Field(_) => None,
            AggregationSelection::Count { .. } => Some("_count"),
            AggregationSelection::Average(_) => Some("_avg"),
            AggregationSelection::Sum(_) => Some("_sum"),
            AggregationSelection::Min(_) => Some("_min"),
            AggregationSelection::Max(_) => Some("_max"),
            AggregationSelection::ElementCount(_) => Some("_elementCount"),
            AggregationSelection::ElementSum { .. } => Some("_elementSum"),
            AggregationSelection::Metrics { .. } => Some("_metrics"),
        }
    }

    fn map_field_types<'a>(
        &self,
        fields: &'a [ScalarFieldRef],
        type_mapper: fn(TypeIdentifier) -> TypeIdentifier,
        arity_mapper: fn(FieldArity) -> FieldArity,
    ) -> impl Iterator<Item = SelectionIdentifier<'a>> {
        let aggregation_name = self.aggregation_name();
        fields.iter().map(move |field| SelectionIdentifier {
            field: SelectionField::Scalar(field),
            aggregation_name,
            typ: field.dm.clone().zip(type_mapper(field.type_identifier())),
            arity: arity_mapper(field.arity()),
        })
    }
}

#[derive(Debug, Clone)]
pub struct CountAllAggregationSelection {
    pub dm: InternalDataModelRef,
}

impl CountAllAggregationSelection {
    pub fn new(dm: InternalDataModelRef) -> Self {
        CountAllAggregationSelection { dm }
    }

    #[inline]
    pub fn type_identifier(&self) -> TypeIdentifier {
        TypeIdentifier::Int
    }

    #[inline]
    pub fn arity(&self) -> FieldArity {
        FieldArity::Required
    }

    pub fn r#type(&self) -> Type {
        self.dm.clone().zip(self.type_identifier())
    }
}

impl<I> From<&'_ Zipper<I>> for CountAllAggregationSelection {
    fn from(zipper: &Zipper<I>) -> Self {
        CountAllAggregationSelection::new(zipper.dm.clone())
    }
}

pub struct SelectionIdentifier<'a> {
    pub field: SelectionField<'a>,
    pub aggregation_name: Option<&'static str>,
    pub typ: Type,
    pub arity: FieldArity,
}

impl<'a> SelectionIdentifier<'a> {
    pub fn db_alias(&self) -> Cow<'a, str> {
        const FIELD_SEPARATOR: &str = "$";
        self.aggregation_name
            .map_or(Cow::Borrowed(self.field.db_name()), |aggregation| {
                Cow::Owned(format!("{aggregation}{FIELD_SEPARATOR}{}", self.field.db_name()))
            })
    }
}

pub enum SelectionField<'a> {
    Scalar(&'a ScalarFieldRef),
    All,
    /// Prisma Lossless fork (H-12 P1): an entry of `_metrics`, named by its position.
    Metric(&'a Metric),
}

impl<'a> SelectionField<'a> {
    pub fn name(&self) -> &'a str {
        match self {
            Self::Scalar(f) => f.name(),
            Self::All => "_all",
            Self::Metric(m) => &m.position,
        }
    }

    pub fn db_name(&self) -> &'a str {
        match self {
            Self::Scalar(f) => f.db_name(),
            Self::All => "_all",
            Self::Metric(m) => &m.position,
        }
    }

    pub fn as_scalar(&self) -> Option<&'a ScalarFieldRef> {
        match self {
            Self::Scalar(f) => Some(f),
            Self::All | Self::Metric(_) => None,
        }
    }
}
