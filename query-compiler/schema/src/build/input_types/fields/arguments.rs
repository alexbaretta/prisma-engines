use super::*;
use constants::args;
use input_types::objects::order_by_objects::OrderByOptions;
use mutations::create_one;
use objects::*;
use query_structure::{CompositeFieldRef, prelude::ParentContainer};

/// Builds "where" argument.
pub(crate) fn where_argument<'a>(ctx: &'a QuerySchema, model: &Model) -> InputField<'a> {
    let where_object = filter_objects::where_object_type(ctx, model.into());

    input_field(args::WHERE.to_owned(), vec![InputType::object(where_object)], None).optional()
}

/// Builds "where" argument which input type is the where unique type of the input builder.
pub(crate) fn where_unique_argument(ctx: &QuerySchema, model: Model) -> InputField<'_> {
    let input_object_type = filter_objects::where_unique_object_type(ctx, model);
    input_field(args::WHERE.to_owned(), vec![InputType::object(input_object_type)], None)
}

/// Builds "relationLoadStrategy" argument, if the corresponding functionality is available.
pub(crate) fn relation_load_strategy_argument(ctx: &QuerySchema) -> Option<InputField<'_>> {
    enum_types::relation_load_strategy(ctx).map(|load_strategy_type| {
        input_field(
            args::RELATION_LOAD_STRATEGY,
            vec![InputType::Enum(load_strategy_type)],
            None,
        )
        .optional()
    })
}

/// Prisma Lossless fork (raw SQL sweep, I-L): the root finds' "rowLock" argument, on PostgreSQL.
pub(crate) fn row_lock_argument(ctx: &QuerySchema) -> Option<InputField<'_>> {
    enum_types::row_lock_mode(ctx)
        .map(|row_lock_mode| input_field(args::ROW_LOCK, vec![InputType::Enum(row_lock_mode)], None).optional())
}

/// Builds "where" (unique), "relationLoadStrategy" and (PostgreSQL) "rowLock" arguments for the
/// root findUnique fields.
pub(crate) fn find_unique_arguments(ctx: &QuerySchema, model: Model) -> Vec<InputField<'_>> {
    std::iter::once(where_unique_argument(ctx, model))
        .chain(relation_load_strategy_argument(ctx))
        .chain(row_lock_argument(ctx))
        .collect()
}

/// Builds "where" (unique) and "relationLoadStrategy" arguments intended for the delete field.
pub(crate) fn delete_one_arguments(ctx: &QuerySchema, model: Model) -> Vec<InputField<'_>> {
    std::iter::once(where_unique_argument(ctx, model))
        .chain(relation_load_strategy_argument(ctx))
        .collect()
}

/// Builds "where" (unique), "data" and "relationLoadStrategy" arguments intended for the update field.
pub(crate) fn update_one_arguments(ctx: &QuerySchema, model: Model) -> Vec<InputField<'_>> {
    let unique_arg = where_unique_argument(ctx, model.clone());
    let update_types = update_one_objects::update_one_input_types(ctx, model, None);

    let mut args = vec![input_field(args::DATA.to_owned(), update_types, None), unique_arg];

    args.extend(relation_load_strategy_argument(ctx));

    args
}

/// Builds "where" (unique), "create", "update" and "relationLoadStrategy" arguments intended for the upsert field.
pub(crate) fn upsert_arguments(ctx: &QuerySchema, model: Model) -> Vec<InputField<'_>> {
    let where_unique_arg = where_unique_argument(ctx, model.clone());
    let update_types = update_one_objects::update_one_input_types(ctx, model.clone(), None);
    let create_types = create_one::create_one_input_types(ctx, model, None);

    let mut args = vec![
        where_unique_arg,
        input_field(args::CREATE.to_owned(), create_types, None),
        input_field(args::UPDATE.to_owned(), update_types, None),
    ];

    args.extend(relation_load_strategy_argument(ctx));

    args
}

/// Builds "where", "data" and "limit" arguments intended for the update many field.
pub(crate) fn update_many_arguments(ctx: &QuerySchema, model: Model) -> Vec<InputField<'_>> {
    let update_many_types = update_many_objects::update_many_input_types(ctx, model.clone(), None);
    let where_arg = where_argument(ctx, &model);
    let limit_arg = input_field(args::LIMIT, vec![InputType::int()], None).optional();

    vec![
        input_field(args::DATA.to_owned(), update_many_types, None),
        where_arg,
        limit_arg,
    ]
}

/// Builds "where" and "limit" argument intended for the delete many field.
pub(crate) fn delete_many_arguments(ctx: &QuerySchema, model: Model) -> Vec<InputField<'_>> {
    let where_arg = where_argument(ctx, &model);

    vec![
        where_arg,
        input_field(args::LIMIT, vec![InputType::int()], None).optional(),
    ]
}

/// Builds "many records where" arguments based on the given model and field.
pub(crate) fn many_records_output_field_arguments(ctx: &QuerySchema, field: ModelField) -> Vec<InputField<'_>> {
    match field {
        ModelField::Scalar(_) => vec![],

        // To-many relation.
        ModelField::Relation(rf) if rf.is_list() => relation_to_many_selection_arguments(ctx, rf.related_model()),

        // To-one optional relation.
        ModelField::Relation(rf) if !rf.is_required() => relation_to_one_selection_arguments(ctx, rf.related_model()),

        // To-one required relation.
        ModelField::Relation(_) => vec![],

        // To-many composite.
        ModelField::Composite(cf) if cf.is_list() => composite_selection_arguments(ctx, cf),

        // To-one composite.
        ModelField::Composite(_) => vec![],
    }
}

/// Builds "many records where" arguments for to-many relation selection sets.
pub(crate) fn relation_to_many_selection_arguments(ctx: &QuerySchema, model: Model) -> Vec<InputField<'_>> {
    ManyRecordsSelectionArgumentsBuilder::new(ctx, model)
        .include_distinct()
        .build()
}

/// Builds "many records where" arguments for to-many relation selection sets.
pub(crate) fn relation_to_one_selection_arguments(ctx: &QuerySchema, model: Model) -> Vec<InputField<'_>> {
    vec![where_argument(ctx, &model)]
}

/// Builds "many composite where" arguments for to-many composite selection sets.
pub(crate) fn composite_selection_arguments(_ctx: &QuerySchema, _cf: CompositeFieldRef) -> Vec<InputField<'_>> {
    vec![]
}

// Builds "orderBy" argument.
pub(crate) fn order_by_argument(
    ctx: &QuerySchema,
    container: ParentContainer,
    options: OrderByOptions,
) -> InputField<'_> {
    let order_object_type = InputType::object(order_by_objects::order_by_object_type(ctx, container, options));

    input_field(
        args::ORDER_BY.to_owned(),
        vec![InputType::list(order_object_type.clone()), order_object_type],
        None,
    )
    .optional()
}

pub(crate) fn take_argument<'a>(model: &Model) -> InputField<'a> {
    pagination_argument(args::TAKE, model)
}

pub(crate) fn skip_argument<'a>(model: &Model) -> InputField<'a> {
    pagination_argument(args::SKIP, model)
}

fn pagination_argument<'a>(arg: &'static str, model: &Model) -> InputField<'a> {
    let arg = input_field(arg, vec![InputType::int()], None).optional();
    if model.has_unique_identifier() {
        arg
    } else {
        arg.with_requires_other_fields([args::ORDER_BY])
    }
}

pub(crate) fn group_by_arguments(ctx: &QuerySchema, model: Model) -> Vec<InputField<'_>> {
    let field_enum_type = InputType::Enum(model_field_enum(&model));
    let filter_object = InputType::object(filter_objects::scalar_filter_object_type(ctx, model.clone(), true));
    let truncate = group_by_truncate_argument(ctx, &model);
    let unnest = group_by_unnest_argument(&model, ctx);
    let element_path = element_path_argument(ctx, &model);

    let mut arguments = vec![
        where_argument(ctx, &model),
        order_by_argument(ctx, model.clone().into(), OrderByOptions::new().with_aggregates()),
        input_field(
            args::BY,
            vec![InputType::list(field_enum_type.clone()), field_enum_type],
            None,
        ),
        input_field(args::HAVING, vec![filter_object], None).optional(),
        take_argument(&model),
        skip_argument(&model),
    ];
    arguments.extend(truncate);
    arguments.extend(unnest);
    arguments.extend(element_path);
    arguments
}

/// Prisma Lossless fork (H-4): `elementPath: { <Json field>: [String] }` on aggregate and groupBy,
/// the path inside each array element that `_elementSum` sums.
pub(crate) fn element_path_argument<'a>(ctx: &'a QuerySchema, model: &Model) -> Option<InputField<'a>> {
    let json_fields =
        crate::build::output_types::aggregation::collect_element_aggregate_fields(ctx, &model.clone().into());
    if json_fields.is_empty() {
        return None;
    }

    let mut input_object = init_input_object_type(Identifier::new_prisma(format!("{}ElementPathInput", model.name())));
    input_object.set_fields(move || {
        json_fields
            .iter()
            .map(|field| {
                simple_input_field(field.name().to_owned(), InputType::list(InputType::string()), None).optional()
            })
            .collect()
    });

    Some(input_field(args::ELEMENT_PATH, vec![InputType::object(input_object)], None).optional())
}

/// Prisma Lossless fork (H-7, H-12 P2): `unnest: { <Json field>: true | { path, where? } }` on
/// PostgreSQL, for models with non-list `Json` fields.
fn group_by_unnest_argument<'a>(model: &Model, ctx: &'a QuerySchema) -> Option<InputField<'a>> {
    if !ctx.connector.is_postgres() {
        return None;
    }
    let json_fields: Vec<_> = model
        .fields()
        .scalar()
        .filter(|field| field.type_identifier() == query_structure::TypeIdentifier::Json && !field.is_list())
        .collect();
    if json_fields.is_empty() {
        return None;
    }

    // Prisma Lossless fork (H-12 P2): `{ path, where?: { startsWith?, gt? } }`, the strings at a path.
    let mut element_where = init_input_object_type(Identifier::new_prisma("JsonUnnestElementWhereInput"));
    element_where.set_fields(|| {
        vec![
            simple_input_field(constants::filters::STARTS_WITH, InputType::string(), None).optional(),
            simple_input_field(constants::filters::GREATER_THAN, InputType::string(), None).optional(),
        ]
    });
    let mut path_form = init_input_object_type(Identifier::new_prisma("JsonUnnestPathInput"));
    path_form.set_fields(move || {
        vec![
            simple_input_field(constants::metrics::PATH, InputType::list(InputType::string()), None),
            simple_input_field(constants::metrics::WHERE, InputType::object(element_where), None).optional(),
        ]
    });

    let mut input_object =
        init_input_object_type(Identifier::new_prisma(format!("{}GroupByUnnestInput", model.name())));
    input_object.set_fields(move || {
        json_fields
            .iter()
            .map(|field| {
                input_field(
                    field.name().to_owned(),
                    vec![InputType::boolean(), InputType::object(path_form.clone())],
                    None,
                )
                .optional()
            })
            .collect()
    });

    Some(input_field(args::UNNEST, vec![InputType::object(input_object)], None).optional())
}

/// Prisma Lossless fork (H-3): `truncate: { <DateTime field>: 'day' | ... }` on PostgreSQL, for models
/// with non-list `DateTime` fields.
fn group_by_truncate_argument<'a>(ctx: &'a QuerySchema, model: &Model) -> Option<InputField<'a>> {
    if !ctx.connector.is_postgres() {
        return None;
    }
    let date_fields: Vec<_> = model
        .fields()
        .scalar()
        .filter(|field| field.type_identifier() == query_structure::TypeIdentifier::DateTime && !field.is_list())
        .collect();
    if date_fields.is_empty() {
        return None;
    }

    let unit_enum = EnumType::string(
        Identifier::new_prisma("DateTimeTruncation"),
        query_structure::DateTruncUnit::ALL
            .into_iter()
            .map(|unit| unit.as_str().to_owned())
            .collect(),
    );
    let mut input_object =
        init_input_object_type(Identifier::new_prisma(format!("{}GroupByTruncateInput", model.name())));
    input_object.set_fields(move || {
        date_fields
            .iter()
            .map(|field| {
                simple_input_field(field.name().to_owned(), InputType::Enum(unit_enum.clone()), None).optional()
            })
            .collect()
    });

    Some(input_field(args::TRUNCATE, vec![InputType::object(input_object)], None).optional())
}

pub(crate) struct ManyRecordsSelectionArgumentsBuilder<'a> {
    ctx: &'a QuerySchema,
    model: Model,
    include_distinct: bool,
    include_relation_load_strategy: bool,
}

impl<'a> ManyRecordsSelectionArgumentsBuilder<'a> {
    pub(crate) fn new(ctx: &'a QuerySchema, model: Model) -> Self {
        Self {
            ctx,
            model,
            include_distinct: false,
            include_relation_load_strategy: false,
        }
    }

    pub(crate) fn include_distinct(mut self) -> Self {
        self.include_distinct = true;
        self
    }

    pub(crate) fn include_relation_load_strategy(mut self) -> Self {
        self.include_relation_load_strategy = true;
        self
    }

    pub(crate) fn build(self) -> Vec<InputField<'a>> {
        [
            where_argument(self.ctx, &self.model),
            order_by_argument(
                self.ctx,
                self.model.clone().into(),
                OrderByOptions {
                    include_relations: true,
                    include_scalar_aggregations: false,
                    include_full_text_search: self.ctx.can_full_text_search(),
                },
            ),
        ]
        .into_iter()
        .chain(self.model.has_unique_identifier().then(|| {
            let unique_input_type =
                InputType::object(filter_objects::where_unique_object_type(self.ctx, self.model.clone()));
            input_field(args::CURSOR, vec![unique_input_type], None).optional()
        }))
        .chain([take_argument(&self.model), skip_argument(&self.model)])
        .chain(self.include_distinct.then(|| {
            let input_types = list_union_type(InputType::Enum(model_field_enum(&self.model)), true);
            input_field(args::DISTINCT, input_types, None).optional()
        }))
        .chain(
            self.include_relation_load_strategy
                .then(|| relation_load_strategy_argument(self.ctx))
                .flatten(),
        )
        .collect()
    }
}

/// Prisma Lossless fork (H-12 P1): `metrics: [<Model>MetricInput]` on aggregate, PostgreSQL only.
/// Each entry holds one of `count: true`, `sum: { field, path? }` and `elementSum: { field, arrayPath,
/// valuePath, elementWhere? }`, and an optional `where` (its `FILTER` condition).
pub(crate) fn metrics_argument<'a>(ctx: &'a QuerySchema, model: &Model) -> Option<InputField<'a>> {
    use constants::metrics;
    use query_structure::{ScalarField, TypeIdentifier};

    if !ctx.connector.is_postgres() {
        return None;
    }

    let scalars: Vec<ScalarField> = model.fields().scalar().filter(|field| !field.is_list()).collect();
    let field_enum = |suffix: &str, accepts: fn(TypeIdentifier) -> bool| {
        let names: Vec<String> = scalars
            .iter()
            .filter(|field| accepts(field.type_identifier()))
            .map(|field| field.name().to_owned())
            .collect();
        (!names.is_empty())
            .then(|| EnumType::string(Identifier::new_prisma(format!("{}{suffix}", model.name())), names))
    };
    let sum_fields = field_enum("MetricSumField", |typ| {
        matches!(
            typ,
            TypeIdentifier::Int | TypeIdentifier::BigInt | TypeIdentifier::Decimal | TypeIdentifier::Json
        )
    });
    let json_fields = field_enum("MetricJsonField", |typ| typ == TypeIdentifier::Json);
    let strings = || InputType::list(InputType::string());

    let sum_input = sum_fields.map(|sum_fields| {
        let mut input = init_input_object_type(Identifier::new_prisma(format!("{}MetricSumInput", model.name())));
        input.set_fields(move || {
            vec![
                simple_input_field(metrics::FIELD, InputType::enum_type(sum_fields), None),
                simple_input_field(metrics::PATH, strings(), None).optional(),
            ]
        });
        input
    });

    let element_sum_input = json_fields.map(|json_fields| {
        let mut element_where = init_input_object_type(Identifier::new_prisma("MetricElementWhereInput"));
        element_where.set_fields(move || {
            vec![
                simple_input_field(metrics::VALUE_PATH, strings(), None),
                simple_input_field(metrics::IN, strings(), None),
            ]
        });
        let mut input =
            init_input_object_type(Identifier::new_prisma(format!("{}MetricElementSumInput", model.name())));
        input.set_fields(move || {
            vec![
                simple_input_field(metrics::FIELD, InputType::enum_type(json_fields), None),
                simple_input_field(metrics::ARRAY_PATH, strings(), None),
                simple_input_field(metrics::VALUE_PATH, strings(), None),
                simple_input_field(metrics::ELEMENT_WHERE, InputType::object(element_where), None).optional(),
            ]
        });
        input
    });

    let where_object = filter_objects::where_object_type(ctx, model.into());
    let mut metric_input = init_input_object_type(Identifier::new_prisma(format!("{}MetricInput", model.name())));
    metric_input.set_fields(move || {
        let mut fields = vec![simple_input_field(metrics::COUNT, InputType::boolean(), None).optional()];
        fields
            .extend(sum_input.map(|input| simple_input_field(metrics::SUM, InputType::object(input), None).optional()));
        fields.extend(
            element_sum_input
                .map(|input| simple_input_field(metrics::ELEMENT_SUM, InputType::object(input), None).optional()),
        );
        fields.push(simple_input_field(metrics::WHERE, InputType::object(where_object), None).optional());
        fields
    });

    Some(
        input_field(
            args::METRICS,
            vec![InputType::list(InputType::object(metric_input))],
            None,
        )
        .optional(),
    )
}

/// Prisma Lossless fork (H-12 P3): the root findMany arguments `keysetAfter` (a list of the orderBy
/// key values, declared as Json since their types differ; the engine converts each to its key's
/// type) and `orStrategy: { union: [{ orderBy }, ..] }`, PostgreSQL only.
pub(crate) fn keyset_arguments<'a>(ctx: &'a QuerySchema, model: &Model) -> Vec<InputField<'a>> {
    if !ctx.connector.is_postgres() {
        return Vec::new();
    }

    let order_by_options = OrderByOptions {
        include_relations: true,
        include_scalar_aggregations: false,
        include_full_text_search: ctx.can_full_text_search(),
    };
    let branch_model = model.clone();
    let mut branch = init_input_object_type(Identifier::new_prisma(format!("{}OrUnionBranchInput", model.name())));
    branch.set_fields(move || vec![order_by_argument(ctx, branch_model.into(), order_by_options).required()]);

    let mut strategy = init_input_object_type(Identifier::new_prisma(format!("{}OrStrategyInput", model.name())));
    strategy.set_fields(move || {
        vec![simple_input_field(
            args::UNION,
            InputType::list(InputType::object(branch)),
            None,
        )]
    });

    vec![
        input_field(args::KEYSET_AFTER, vec![InputType::list(InputType::json())], None).optional(),
        input_field(args::OR_STRATEGY, vec![InputType::object(strategy)], None).optional(),
    ]
}
