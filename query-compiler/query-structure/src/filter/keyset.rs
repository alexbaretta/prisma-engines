//! Prisma Lossless fork (H-12 P3): keyset paging and an OR found as a UNION ALL of index-ordered
//! branches (PostgreSQL).

use crate::{Filter, JsonOrderPath, PrismaValue, ScalarFieldRef, SortOrder};

/// One ordering key of a keyset: a plain scalar field, `COALESCE` of fields of one type, or (raw SQL
/// sweep, I-3) the text a JSON ordering reads, which may be null.
#[derive(Debug, Clone, Eq, Hash, PartialEq)]
pub enum KeysetKey {
    Field(ScalarFieldRef),
    Coalesce(Vec<ScalarFieldRef>),
    JsonText(ScalarFieldRef, JsonOrderPath),
}

impl KeysetKey {
    /// The fields the key reads: one, or the coalesced ones (all of one type).
    pub fn fields(&self) -> &[ScalarFieldRef] {
        match self {
            KeysetKey::Field(field) => std::slice::from_ref(field),
            KeysetKey::Coalesce(fields) => fields,
            KeysetKey::JsonText(field, _) => std::slice::from_ref(field),
        }
    }

    /// Whether the key's value can be null (a JSON text key: a missing path is NULL).
    pub fn is_nullable(&self) -> bool {
        matches!(self, KeysetKey::JsonText(..))
    }
}

/// `(k1, k2, ..) > (v1, v2, ..)`, or `<` when the keys sort descending (every key sorts the same
/// way). `values` align with `keys` and have the keys' types; a nullable key's value may be
/// `Null`, and its nulls sort last ascending and first descending.
#[derive(Debug, Clone, Eq, Hash, PartialEq)]
pub struct KeysetFilter {
    pub keys: Vec<KeysetKey>,
    pub values: Vec<PrismaValue>,
    pub sort_order: SortOrder,
}

/// One branch of an [`OrUnionFilter`]: its filter (the common conditions, its OR branch and its
/// keyset) and its ordering keys, which sort its rows as the root ordering does.
#[derive(Debug, Clone, Eq, Hash, PartialEq)]
pub struct OrUnionBranch {
    pub filter: Filter,
    pub order_by: Vec<(KeysetKey, SortOrder)>,
}

/// `primary key IN (SELECT pk FROM ((SELECT pk FROM t WHERE <branch> ORDER BY <branch keys> LIMIT
/// take) UNION ALL ..) AS u)`. The IN removes a row two branches return.
#[derive(Debug, Clone, Eq, Hash, PartialEq)]
pub struct OrUnionFilter {
    pub primary_key: Vec<ScalarFieldRef>,
    pub branches: Vec<OrUnionBranch>,
    pub take: i64,
}

impl From<KeysetFilter> for Filter {
    fn from(filter: KeysetFilter) -> Self {
        Filter::Keyset(filter)
    }
}

impl From<OrUnionFilter> for Filter {
    fn from(filter: OrUnionFilter) -> Self {
        Filter::OrUnion(filter)
    }
}
