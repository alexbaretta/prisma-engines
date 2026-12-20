//! Prisma Lossless fork (feature A, H-13): a database time (transaction or statement) as an input
//! value.
//!
//! The positions that accept the clock are exactly those that call these helpers, so this query
//! schema is the single source of truth for them (validation and the DMMF both derive from it).

use super::*;
use constants::db_clock;

/// `types` plus the database clock.
pub(crate) fn with_db_clock_input(mut types: Vec<InputType<'_>>) -> Vec<InputType<'_>> {
    types.push(InputType::object(db_clock_input_object_type()));
    types
}

/// Whether a value of `sf` may be written as the database clock: a non-list `DateTime` that is not
/// part of its model's primary identifier (whose new value must be known without the database).
pub(crate) fn accepts_db_clock_write(sf: &ScalarFieldRef) -> bool {
    sf.type_identifier() == TypeIdentifier::DateTime
        && !sf.is_list()
        && sf
            .container()
            .as_model()
            .is_none_or(|model| !model.primary_identifier().contains(sf.name()))
}

fn db_clock_input_object_type<'a>() -> InputObjectType<'a> {
    let mut object = init_input_object_type(Identifier::new_prisma(db_clock::TYPE_NAME));
    object.set_tag(ObjectTag::DbClock);
    object.set_fields(|| {
        vec![
            input_field(db_clock::INSTANT, vec![InputType::string()], None),
            input_field(db_clock::OFFSET_SECONDS, vec![InputType::decimal()], None)
                .optional()
                .parameterizable(),
            input_field(db_clock::OFFSET_MONTHS, vec![InputType::int()], None)
                .optional()
                .parameterizable(),
        ]
    });
    object
}
