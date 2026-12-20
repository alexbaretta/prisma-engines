use crate::{CompositeFieldRef, RelationFieldRef, ScalarFieldRef};
use prisma_value::PrismaValue;
use std::fmt::Display;

#[derive(Clone, Copy, PartialEq, Debug, Eq, Hash)]
pub enum SortOrder {
    Ascending,
    Descending,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum NullsOrder {
    First,
    Last,
}

#[derive(Clone, Copy, PartialEq, Debug, Eq, Hash)]
pub enum SortAggregation {
    Count,
    Avg,
    Sum,
    Min,
    Max,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum OrderBy {
    Scalar(OrderByScalar),
    ScalarAggregation(OrderByScalarAggregation),
    ToManyAggregation(OrderByToManyAggregation),
    Relevance(OrderByRelevance),
    /// Prisma Lossless fork (H-12 P3): by `COALESCE(f1, f2, ..)` (PostgreSQL).
    Coalesce(OrderByCoalesce),
}

impl OrderBy {
    pub fn path(&self) -> Option<&[OrderByHop]> {
        match self {
            OrderBy::Scalar(o) => Some(&o.path),
            OrderBy::ToManyAggregation(o) => Some(&o.path),
            OrderBy::ScalarAggregation(_) => None,
            OrderBy::Relevance(_) => None,
            OrderBy::Coalesce(_) => None,
        }
    }

    pub fn sort_order(&self) -> SortOrder {
        match self {
            OrderBy::Scalar(o) => o.sort_order,
            OrderBy::ScalarAggregation(o) => o.sort_order,
            OrderBy::ToManyAggregation(o) => o.sort_order,
            OrderBy::Relevance(o) => o.sort_order,
            OrderBy::Coalesce(o) => o.sort_order,
        }
    }

    pub fn field(&self) -> Option<ScalarFieldRef> {
        match self {
            OrderBy::Scalar(o) => Some(o.field.clone()),
            OrderBy::ScalarAggregation(o) => Some(o.field.clone()),
            OrderBy::ToManyAggregation(_) => None,
            OrderBy::Relevance(_) => None,
            OrderBy::Coalesce(_) => None,
        }
    }

    pub fn contains_relation_hops(&self) -> bool {
        match self.path() {
            Some(path) => path.iter().any(|hop| matches!(hop, &OrderByHop::Relation(_))),
            None => false,
        }
    }

    pub fn scalar(
        field: ScalarFieldRef,
        path: Vec<OrderByHop>,
        sort_order: SortOrder,
        nulls_order: Option<NullsOrder>,
    ) -> Self {
        Self::Scalar(OrderByScalar {
            field,
            path,
            sort_order,
            nulls_order,
            json_path: None,
        })
    }

    /// Prisma Lossless fork (H-5, raw SQL sweep I-3): ordering by the value `json_path` reads inside
    /// the Json `field`.
    pub fn scalar_json_path(
        field: ScalarFieldRef,
        path: Vec<OrderByHop>,
        json_path: JsonOrderPath,
        sort_order: SortOrder,
        nulls_order: Option<NullsOrder>,
    ) -> Self {
        Self::Scalar(OrderByScalar {
            field,
            path,
            sort_order,
            nulls_order,
            json_path: Some(json_path),
        })
    }

    pub fn scalar_aggregation(field: ScalarFieldRef, sort_order: SortOrder, sort_aggregation: SortAggregation) -> Self {
        Self::ScalarAggregation(OrderByScalarAggregation {
            field,
            sort_order,
            sort_aggregation,
        })
    }

    pub fn to_many_aggregation(
        path: Vec<OrderByHop>,
        sort_order: SortOrder,
        sort_aggregation: SortAggregation,
    ) -> Self {
        Self::ToManyAggregation(OrderByToManyAggregation {
            path,
            sort_order,
            sort_aggregation,
        })
    }

    pub fn relevance(
        fields: Vec<ScalarFieldRef>,
        search: PrismaValue,
        sort_order: SortOrder,
        path: Vec<OrderByHop>,
    ) -> Self {
        Self::Relevance(OrderByRelevance {
            fields,
            sort_order,
            search,
            path,
        })
    }
}

/// Describes a hop over to a relation or composite for an orderBy statement.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum OrderByHop {
    Relation(RelationFieldRef),
    Composite(CompositeFieldRef),
}

impl std::fmt::Debug for OrderByHop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Relation(rf) => f.debug_tuple("Relation").field(&format!("{rf}")).finish(),
            Self::Composite(cf) => f.debug_tuple("Composite").field(&format!("{cf}")).finish(),
        }
    }
}

impl OrderByHop {
    pub fn as_relation_hop(&self) -> Option<&RelationFieldRef> {
        match self {
            OrderByHop::Relation(rf) => Some(rf),
            OrderByHop::Composite(_) => None,
        }
    }
}

impl From<&RelationFieldRef> for OrderByHop {
    fn from(rf: &RelationFieldRef) -> Self {
        rf.clone().into()
    }
}

impl From<&CompositeFieldRef> for OrderByHop {
    fn from(cf: &CompositeFieldRef) -> Self {
        cf.clone().into()
    }
}

impl From<RelationFieldRef> for OrderByHop {
    fn from(rf: RelationFieldRef) -> Self {
        Self::Relation(rf)
    }
}

impl From<CompositeFieldRef> for OrderByHop {
    fn from(cf: CompositeFieldRef) -> Self {
        Self::Composite(cf)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct OrderByScalar {
    pub field: ScalarFieldRef,
    pub path: Vec<OrderByHop>,
    pub sort_order: SortOrder,
    pub nulls_order: Option<NullsOrder>,
    /// Prisma Lossless fork (H-5): order by the value at this path inside a Json field (PostgreSQL
    /// `#>`), not by the field itself.
    pub json_path: Option<JsonOrderPath>,
}

/// Prisma Lossless fork (H-5, raw SQL sweep I-3): the value an ordering reads inside a Json field.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct JsonOrderPath {
    /// The path from the field's document (to the array, when `element_where` is given).
    pub path: Vec<String>,
    /// The first element of the array at `path` whose member `key` is the string `equals`, then
    /// the path inside that element.
    pub element_where: Option<JsonElementWhere>,
    /// Order by the value's text (`#>>`) instead of its jsonb value, in this collation.
    pub text: Option<JsonTextCollation>,
}

/// Prisma Lossless fork (raw SQL sweep, I-3): selecting an array element by a string member.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct JsonElementWhere {
    pub key: String,
    pub equals: String,
    /// The path inside the selected element.
    pub path: Vec<String>,
}

/// Prisma Lossless fork (raw SQL sweep, I-3): the collation of a JSON text ordering.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum JsonTextCollation {
    /// The database's collation.
    Database,
    /// Byte order (`COLLATE "C"`).
    Bytes,
}

impl OrderByScalar {
    /// Whether the ordered value can be NULL: a nullable field, or a value inside a Json document
    /// (a missing path is NULL).
    pub fn is_nullable(&self) -> bool {
        !self.field.is_required() || self.json_path.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OrderByScalarAggregation {
    pub field: ScalarFieldRef,
    pub sort_order: SortOrder,
    pub sort_aggregation: SortAggregation,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OrderByToManyAggregation {
    pub path: Vec<OrderByHop>,
    pub sort_order: SortOrder,
    pub sort_aggregation: SortAggregation,
}

impl OrderByToManyAggregation {
    pub fn intermediary_hops(&self) -> &[OrderByHop] {
        let (_, rest) = self
            .path
            .split_last()
            .expect("An order by relation aggregation has to have at least one hop");

        rest
    }

    pub fn aggregation_hop(&self) -> &OrderByHop {
        self.path
            .last()
            .expect("An order by relation aggregation has to have at least one hop")
    }
}

/// Prisma Lossless fork (H-12 P3): ordering by the first non-null of `fields` (one scalar type).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OrderByCoalesce {
    pub fields: Vec<ScalarFieldRef>,
    pub sort_order: SortOrder,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OrderByRelevance {
    pub fields: Vec<ScalarFieldRef>,
    pub sort_order: SortOrder,
    pub search: PrismaValue,
    pub path: Vec<OrderByHop>,
}

impl Display for SortOrder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SortOrder::Ascending => f.write_str("ASC"),
            SortOrder::Descending => f.write_str("DESC"),
        }
    }
}

impl From<ScalarFieldRef> for OrderBy {
    fn from(field: ScalarFieldRef) -> Self {
        Self::Scalar(OrderByScalar {
            field,
            path: vec![],
            sort_order: SortOrder::Ascending,
            nulls_order: None,
            json_path: None,
        })
    }
}
