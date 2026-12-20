//! Prisma Lossless fork (H-12 P3): `_coalesce` orderings, `keysetAfter` and `orStrategy: { union }`
//! (PostgreSQL; the query schema offers them there only).

use super::*;
use crate::{QueryGraphBuilderError, QueryGraphBuilderResult, query_document::ParsedInputMap};
use bigdecimal::BigDecimal;
use query_structure::{
    Filter, KeysetFilter, KeysetKey, NullsOrder, OrUnionBranch, OrUnionFilter, OrderBy, PrismaValue, QueryArguments,
    ScalarCompare, ScalarFieldRef, SortOrder, Take, TypeIdentifier, prelude::*,
};
use schema::constants::args;
use std::str::FromStr;

/// The raw `keysetAfter` and `orStrategy` arguments of a findMany, applied once the other arguments
/// (where, orderBy, take, skip, cursor, distinct) are known.
#[derive(Default)]
pub(crate) struct KeysetArguments<'a> {
    pub(crate) keyset_after: Option<ParsedInputValue<'a>>,
    pub(crate) or_strategy: Option<ParsedInputValue<'a>>,
}

impl<'a> KeysetArguments<'a> {
    /// Takes `keysetAfter` and `orStrategy` out of `arguments`.
    pub(crate) fn take_from(arguments: &mut Vec<crate::query_document::ParsedArgument<'a>>) -> Self {
        let mut keyset = Self::default();
        arguments.retain_mut(|argument| match argument.name.as_str() {
            args::KEYSET_AFTER => {
                keyset.keyset_after = Some(std::mem::replace(&mut argument.value, ParsedInputValue::List(vec![])));
                false
            }
            args::OR_STRATEGY => {
                keyset.or_strategy = Some(std::mem::replace(&mut argument.value, ParsedInputValue::List(vec![])));
                false
            }
            _ => true,
        });
        keyset
    }
}

/// Applies `_coalesce` orderings (rows whose coalesced fields are all null are excluded; a cursor is
/// refused), then the union (`orStrategy`) and the keyset (`keysetAfter`) as filters.
pub(crate) fn apply_keyset_arguments(
    mut args: QueryArguments,
    keyset: KeysetArguments<'_>,
    model: &Model,
) -> QueryGraphBuilderResult<QueryArguments> {
    let coalesced: Vec<Filter> = args
        .order_by
        .iter()
        .filter_map(|order_by| match order_by {
            OrderBy::Coalesce(coalesce) => Some(Filter::or(
                coalesce
                    .fields
                    .iter()
                    .map(|field| field.not_equals(PrismaValue::Null))
                    .collect(),
            )),
            _ => None,
        })
        .collect();
    if !coalesced.is_empty() && args.cursor.is_some() {
        return Err(input_error(
            "`cursor` cannot be combined with a `_coalesce` ordering; use `keysetAfter`.",
        ));
    }

    let root_keys = match (&keyset.keyset_after, &keyset.or_strategy) {
        (None, None) => None,
        _ => Some(keyset_keys(&args.order_by, "orderBy")?),
    };

    let values = match (keyset.keyset_after, &root_keys) {
        (Some(raw), Some((keys, _))) => {
            if args.cursor.is_some() || args.skip.is_some() {
                return Err(input_error("`keysetAfter` cannot be combined with `cursor` or `skip`."));
            }
            Some(keyset_values(raw, keys)?)
        }
        _ => None,
    };

    let union = match (keyset.or_strategy, &root_keys) {
        (Some(raw), Some((_, orders))) => Some(or_union(raw, &args, model, orders, values.as_deref())?),
        _ => None,
    };

    let mut added: Vec<Filter> = coalesced;
    if let (Some(values), Some((keys, orders))) = (values, root_keys) {
        added.push(
            KeysetFilter {
                keys,
                values,
                sort_order: single_direction(&orders)?,
            }
            .into(),
        );
    }
    added.extend(union.map(Filter::from));

    if !added.is_empty() {
        let mut conditions: Vec<Filter> = args.filter.take().into_iter().collect();
        conditions.extend(added);
        args.filter = Some(Filter::and(conditions));
    }
    Ok(args)
}

/// The keys of a keyset ordering: plain scalar fields of the model or `_coalesce`.
fn keyset_keys(order_by: &[OrderBy], context: &str) -> QueryGraphBuilderResult<(Vec<KeysetKey>, Vec<SortOrder>)> {
    if order_by.is_empty() {
        return Err(input_error(format!(
            "`keysetAfter` and `orStrategy` need an `{context}` to page by."
        )));
    }
    order_by
        .iter()
        .map(|order_by| match order_by {
            OrderBy::Scalar(o) if o.path.is_empty() && o.json_path.is_none() && o.nulls_order.is_none() => {
                Ok((KeysetKey::Field(o.field.clone()), o.sort_order))
            }
            // Raw SQL sweep (I-3): a JSON text key, nulls where PostgreSQL puts them by default.
            OrderBy::Scalar(o)
                if o.path.is_empty()
                    && o.json_path.as_ref().is_some_and(|json_path| json_path.text.is_some())
                    && o.nulls_order
                        .as_ref()
                        .is_none_or(|nulls| default_nulls(o.sort_order) == *nulls) =>
            {
                Ok((
                    KeysetKey::JsonText(o.field.clone(), o.json_path.clone().unwrap()),
                    o.sort_order,
                ))
            }
            OrderBy::Coalesce(o) => Ok((KeysetKey::Coalesce(o.fields.clone()), o.sort_order)),
            _ => Err(input_error(format!(
                "`keysetAfter` and `orStrategy` page by plain scalar fields, `_coalesce` and JSON text \
                 (`as: 'text'`, nulls last ascending and first descending) only; `{context}` holds another ordering."
            ))),
        })
        .collect::<QueryGraphBuilderResult<Vec<_>>>()
        .map(|keys| keys.into_iter().unzip())
}

/// Where PostgreSQL sorts nulls by default: last ascending, first descending.
fn default_nulls(sort_order: SortOrder) -> NullsOrder {
    match sort_order {
        SortOrder::Ascending => NullsOrder::Last,
        SortOrder::Descending => NullsOrder::First,
    }
}

fn single_direction(orders: &[SortOrder]) -> QueryGraphBuilderResult<SortOrder> {
    match orders.split_first() {
        Some((first, rest)) if rest.iter().all(|order| order == first) => Ok(*first),
        _ => Err(input_error(
            "`keysetAfter` needs every orderBy key to sort the same way (all asc or all desc).",
        )),
    }
}

/// Converts the `keysetAfter` elements (Json, since their types differ) to their keys' types.
fn keyset_values(raw: ParsedInputValue<'_>, keys: &[KeysetKey]) -> QueryGraphBuilderResult<Vec<PrismaValue>> {
    let elements: Vec<ParsedInputValue<'_>> = raw.try_into()?;
    if elements.len() != keys.len() {
        return Err(input_error(format!(
            "`keysetAfter` holds {} values for {} orderBy keys.",
            elements.len(),
            keys.len()
        )));
    }
    elements
        .into_iter()
        .zip(keys)
        .enumerate()
        .map(|(index, (element, key))| {
            let json = match PrismaValue::try_from(element)? {
                PrismaValue::Json(json) => json,
                _ => unreachable!("the query schema declares keysetAfter as a list of Json"),
            };
            let value: serde_json::Value = serde_json::from_str(&json)
                .map_err(|err| input_error(format!("`keysetAfter[{index}]` is not valid: {err}")))?;
            match (key, value) {
                // Raw SQL sweep (I-3): a JSON text key's position is a string or null.
                (KeysetKey::JsonText(..), serde_json::Value::String(text)) => Ok(PrismaValue::String(text)),
                (KeysetKey::JsonText(..), serde_json::Value::Null) => Ok(PrismaValue::Null),
                (KeysetKey::JsonText(field, _), _) => Err(input_error(format!(
                    "`keysetAfter[{index}]` orders by the text of `{}`: it takes a string or null.",
                    field.name()
                ))),
                (key, value) => key_value(index, &key.fields()[0], value),
            }
        })
        .collect()
}

/// One keyset value in its key's type. DateTime keys finer than milliseconds are refused: the
/// client's Date cannot carry them, and a cursor would skip or repeat rows.
fn key_value(index: usize, field: &ScalarFieldRef, value: serde_json::Value) -> QueryGraphBuilderResult<PrismaValue> {
    use serde_json::Value;
    let mismatch = || {
        input_error(format!(
            "`keysetAfter[{index}]` does not match the type of `{}` ({:?}).",
            field.name(),
            field.type_identifier()
        ))
    };
    let decimal = |value: &Value| match value {
        Value::Number(n) => BigDecimal::from_str(&n.to_string()).ok(),
        Value::String(s) => BigDecimal::from_str(s).ok(),
        _ => None,
    };
    match field.type_identifier() {
        TypeIdentifier::String | TypeIdentifier::UUID => match value {
            Value::String(s) => Ok(PrismaValue::String(s)),
            _ => Err(mismatch()),
        },
        TypeIdentifier::Enum(_) => match value {
            Value::String(s) => Ok(PrismaValue::Enum(s)),
            _ => Err(mismatch()),
        },
        TypeIdentifier::Boolean => value.as_bool().map(PrismaValue::Boolean).ok_or_else(mismatch),
        TypeIdentifier::Int => value.as_i64().map(PrismaValue::Int).ok_or_else(mismatch),
        TypeIdentifier::BigInt => match &value {
            Value::Number(n) => n.as_i64(),
            Value::String(s) => s.parse().ok(),
            _ => None,
        }
        .map(PrismaValue::BigInt)
        .ok_or_else(mismatch),
        TypeIdentifier::Float | TypeIdentifier::Decimal => decimal(&value).map(PrismaValue::Float).ok_or_else(mismatch),
        TypeIdentifier::DateTime => {
            if let Some(native) = field.native_type() {
                let precision = native.args().first().and_then(|p| p.parse::<u32>().ok()).unwrap_or(6);
                if ["Timestamp", "Timestamptz", "Time", "Timetz"].contains(&native.name()) && precision > 3 {
                    return Err(input_error(format!(
                        "`keysetAfter` cannot page by `{}`: @db.{}({precision}) holds more than millisecond \
                         precision, which a Date cannot carry.",
                        field.name(),
                        native.name()
                    )));
                }
            }
            match value {
                Value::String(s) => chrono::DateTime::parse_from_rfc3339(&s)
                    .map(PrismaValue::DateTime)
                    .map_err(|_| mismatch()),
                _ => Err(mismatch()),
            }
        }
        _ => Err(input_error(format!(
            "`keysetAfter` cannot page by `{}` ({:?}).",
            field.name(),
            field.type_identifier()
        ))),
    }
}

/// `orStrategy: { union: [{ orderBy }, ..] }`: one branch per OR branch of the root where.
fn or_union(
    raw: ParsedInputValue<'_>,
    args: &QueryArguments,
    model: &Model,
    root_orders: &[SortOrder],
    keyset_values: Option<&[PrismaValue]>,
) -> QueryGraphBuilderResult<OrUnionFilter> {
    let take = match args.take {
        Take::Some(take) if take > 0 => take,
        Take::One => 1,
        _ => return Err(input_error("`orStrategy` needs a positive `take`.")),
    };
    if args.cursor.is_some() || args.skip.is_some() || args.distinct.is_some() {
        return Err(input_error(
            "`orStrategy` cannot be combined with `cursor`, `skip` or `distinct`.",
        ));
    }
    let (common, or_branches) = split_root_or(args.filter.clone())?;

    let mut strategy: ParsedInputMap<'_> = raw.try_into()?;
    let branch_inputs: Vec<ParsedInputValue<'_>> = strategy
        .swap_remove(args::UNION)
        .expect("the query schema requires orStrategy.union")
        .try_into()?;
    if branch_inputs.len() != or_branches.len() {
        return Err(input_error(format!(
            "`orStrategy.union` holds {} branches for the {} branches of the root `OR`.",
            branch_inputs.len(),
            or_branches.len()
        )));
    }

    let branches = branch_inputs
        .into_iter()
        .zip(or_branches)
        .enumerate()
        .map(|(index, (input, or_branch))| {
            let mut input: ParsedInputMap<'_> = input.try_into()?;
            let order_by = extract_order_by(
                &model.into(),
                input
                    .swap_remove(schema::constants::args::ORDER_BY)
                    .expect("the query schema requires orderBy in a union branch"),
            )?;
            let context = format!("orStrategy.union[{index}].orderBy");
            let (keys, orders) = keyset_keys(&order_by, &context)?;
            if orders != root_orders {
                return Err(input_error(format!(
                    "`{context}` must have as many keys as the root orderBy, each sorting the same way."
                )));
            }

            let mut conditions = common.clone();
            conditions.push(or_branch);
            if let Some(values) = keyset_values {
                conditions.push(
                    KeysetFilter {
                        keys: keys.clone(),
                        values: values.to_vec(),
                        sort_order: single_direction(&orders)?,
                    }
                    .into(),
                );
            }
            Ok(OrUnionBranch {
                filter: Filter::and(conditions),
                order_by: keys.into_iter().zip(orders).collect(),
            })
        })
        .collect::<QueryGraphBuilderResult<Vec<_>>>()?;

    let primary_key = model
        .primary_identifier()
        .as_scalar_fields()
        .expect("a primary identifier of scalar fields");

    Ok(OrUnionFilter {
        primary_key,
        branches,
        take,
    })
}

/// The root where as its common conditions and the branches of its one top-level `OR`.
fn split_root_or(filter: Option<Filter>) -> QueryGraphBuilderResult<(Vec<Filter>, Vec<Filter>)> {
    let conjuncts = match filter {
        Some(Filter::And(conjuncts)) => conjuncts,
        Some(filter) => vec![filter],
        None => vec![],
    };
    let (ors, common): (Vec<Filter>, Vec<Filter>) = conjuncts
        .into_iter()
        .partition(|filter| matches!(filter, Filter::Or(_)));
    match <[Filter; 1]>::try_from(ors) {
        Ok([Filter::Or(branches)]) if branches.len() >= 2 => Ok((common, branches)),
        _ => Err(input_error(
            "`orStrategy` needs the root `where` to hold exactly one `OR` of at least two branches.",
        )),
    }
}

fn input_error(message: impl Into<String>) -> QueryGraphBuilderError {
    QueryGraphBuilderError::InputError(message.into())
}
