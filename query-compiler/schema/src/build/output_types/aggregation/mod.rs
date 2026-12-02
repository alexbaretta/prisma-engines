use super::*;
use query_structure::{ScalarField, prelude::ParentContainer};

pub(crate) mod group_by;
pub(crate) mod plain;

fn field_avg_output_type(ctx: &'_ QuerySchema, field: ScalarField) -> OutputType<'_> {
    match field.type_identifier() {
        TypeIdentifier::Int | TypeIdentifier::BigInt | TypeIdentifier::Float => {
            OutputType::non_list(OutputType::float())
        }
        TypeIdentifier::Decimal => OutputType::non_list(OutputType::decimal()),
        _ => field::map_scalar_output_type_for_field(ctx, field),
    }
}

pub(crate) fn collect_non_list_nor_json_fields(container: &ParentContainer) -> Vec<ScalarField> {
    container
        .fields()
        .into_iter()
        .filter_map(|field| match field {
            ModelField::Scalar(sf) if !sf.is_list() && sf.type_identifier() != TypeIdentifier::Json => Some(sf),
            _ => None,
        })
        .collect()
}

pub(crate) fn collect_numeric_fields(container: &ParentContainer) -> Vec<ScalarField> {
    container
        .fields()
        .into_iter()
        .filter_map(|field| match field {
            ModelField::Scalar(sf) if sf.is_numeric() => Some(sf),
            _ => None,
        })
        .collect()
}

/// Returns an aggregation field with given name if the passed fields contains any fields.
/// Field types inside the object type of the field are determined by the passed mapper fn.
fn aggregation_field<'a, F, G>(
    ctx: &'a QuerySchema,
    name: &str,
    model: &Model,
    fields: Vec<ScalarField>,
    type_mapper: F,
    object_mapper: G,
    is_count: bool,
) -> Option<OutputField<'a>>
where
    F: Fn(&'a QuerySchema, ScalarField) -> OutputType<'a> + Send + Sync + 'static,
    G: Fn(ObjectType<'a>) -> ObjectType<'a>,
{
    if fields.is_empty() {
        None
    } else {
        let object_type = OutputType::object(map_field_aggregation_object(
            ctx,
            model,
            name.trim_start_matches('_'),
            fields,
            type_mapper,
            object_mapper,
            is_count,
        ));

        Some(field_no_arguments(name.to_owned(), object_type, None).nullable())
    }
}

/// Maps the object type for aggregations that operate on a field level.
fn map_field_aggregation_object<'a, F, G>(
    ctx: &'a QuerySchema,
    model: &Model,
    suffix: &str,
    fields: Vec<ScalarField>,
    type_mapper: F,
    object_mapper: G,
    is_count: bool,
) -> ObjectType<'a>
where
    F: Fn(&'a QuerySchema, ScalarField) -> OutputType<'a> + Send + Sync + 'static,
    G: Fn(ObjectType<'a>) -> ObjectType<'a>,
{
    let ident = Identifier::new_prisma(format!(
        "{}{}AggregateOutputType",
        capitalize(model.name()),
        capitalize(suffix)
    ));

    object_mapper(ObjectType::new(ident, move || {
        // Non-numerical fields are always set as nullable
        // This is because when there's no data, doing aggregation on them will return NULL
        fields
            .clone()
            .into_iter()
            .map(|sf| field_no_arguments(sf.name().to_owned(), type_mapper(ctx, sf), None).nullable_if(!is_count))
            .collect()
    }))
}

/// Prisma Lossless fork (H-4): the non-list `Json` fields, on PostgreSQL only (the fields of
/// `_elementCount` and `_elementSum`).
pub(crate) fn collect_element_aggregate_fields(ctx: &QuerySchema, container: &ParentContainer) -> Vec<ScalarField> {
    if !ctx.connector.is_postgres() {
        return Vec::new();
    }
    container
        .fields()
        .into_iter()
        .filter_map(|field| match field {
            ModelField::Scalar(sf) if !sf.is_list() && sf.type_identifier() == TypeIdentifier::Json => Some(sf),
            _ => None,
        })
        .collect()
}

/// Prisma Lossless fork (H-4): `_elementCount` (Int) and `_elementSum` (Decimal) over the elements
/// of `Json` arrays.
pub(crate) fn element_aggregation_fields<'a>(ctx: &'a QuerySchema, model: &Model) -> Vec<OutputField<'a>> {
    let json_fields = collect_element_aggregate_fields(ctx, &model.clone().into());
    let mut fields = Vec::new();
    append_opt(
        &mut fields,
        aggregation_field(
            ctx,
            constants::aggregations::UNDERSCORE_ELEMENT_COUNT,
            model,
            json_fields.clone(),
            |_, _| OutputType::non_list(OutputType::int()),
            std::convert::identity,
            true,
        ),
    );
    append_opt(
        &mut fields,
        aggregation_field(
            ctx,
            constants::aggregations::UNDERSCORE_ELEMENT_SUM,
            model,
            json_fields,
            |_, _| OutputType::non_list(OutputType::decimal()),
            std::convert::identity,
            false,
        ),
    );
    fields
}

/// Prisma Lossless fork (H-12 P1): `_metrics`, the tuple aligned with the `metrics` argument of
/// aggregate (PostgreSQL only). Declared as a list of Json: its elements' types depend on the call
/// (`BigInt` for a count, `Decimal` for the sums); the result node and the client types carry them.
pub(crate) fn metrics_output_field(ctx: &QuerySchema) -> Option<OutputField<'_>> {
    ctx.connector.is_postgres().then(|| {
        field_no_arguments(
            constants::aggregations::UNDERSCORE_METRICS,
            OutputType::list(OutputType::json()),
            None,
        )
        .nullable()
    })
}
