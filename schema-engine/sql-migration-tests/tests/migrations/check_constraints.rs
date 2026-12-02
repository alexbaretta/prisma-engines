//! Prisma Lossless fork (H-1): `@@check(raw("<expression>"), map: "<name>", notValid: true)`.

use psl::parser_database::NoExtensionTypes;
use schema_core::schema_connector::DiffTarget;
use sql_migration_tests::test_api::*;

/// (name, validated, comment) of the table's CHECK constraints, by name.
fn checks(api: &mut TestApi, table: &str) -> Vec<(String, bool, Option<String>)> {
    api.query_raw(
        &format!(
            r#"SELECT conname::text, convalidated, obj_description(oid, 'pg_constraint') FROM pg_constraint WHERE contype = 'c' AND conrelid = '"{table}"'::regclass ORDER BY conname"#
        ),
        &[],
    )
    .into_iter()
    .map(|row| {
        (
            row.at(0).unwrap().to_string().unwrap(),
            row.at(1).unwrap().as_bool().unwrap(),
            row.at(2).unwrap().to_string(),
        )
    })
    .collect()
}

fn managed(name: &str, expression: &str, validated: bool) -> (String, bool, Option<String>) {
    (name.to_owned(), validated, Some(format!("prisma:check {expression}")))
}

const ORDER: &str = r#"
    model Order {
        id     Int    @id
        amount Int
        limit  Int
        status String

        @@check(raw("amount > 0 AND amount <= \"limit\""), map: "Order_amount_check")
        @@check(raw("status IN ('open', 'closed')"), map: "Order_status_check")
    }
"#;

#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn check_constraints_migration_sql(mut api: TestApi) {
    let schema = r#"
        datasource db {
            provider = "postgresql"
        }

        model Order {
            id     Int    @id
            amount Int
            status String

            @@check(raw("amount > 0"), map: "Order_amount_check")
            @@check(raw("status IN ('open', 'closed')"), map: "Order_status_check", notValid: true)
        }
    "#;

    let expected = expect_test::expect![[r#"
        -- CreateSchema
        CREATE SCHEMA IF NOT EXISTS "public";

        -- CreateTable
        CREATE TABLE "Order" (
            "id" INTEGER NOT NULL,
            "amount" INTEGER NOT NULL,
            "status" TEXT NOT NULL,

            CONSTRAINT "Order_pkey" PRIMARY KEY ("id")
        );

        -- AddCheckConstraint
        ALTER TABLE "Order" ADD CONSTRAINT "Order_amount_check" CHECK (amount > 0);
        COMMENT ON CONSTRAINT "Order_amount_check" ON "Order" IS 'prisma:check amount > 0';

        -- AddCheckConstraint
        ALTER TABLE "Order" ADD CONSTRAINT "Order_status_check" CHECK (status IN ('open', 'closed')) NOT VALID;
        COMMENT ON CONSTRAINT "Order_status_check" ON "Order" IS 'prisma:check status IN (''open'', ''closed'')';
    "#]];
    api.expect_sql_for_schema(schema, &expected);
}

#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn check_constraints_are_created_enforced_and_stable(mut api: TestApi) {
    api.schema_push_w_datasource(ORDER).send().assert_green();

    assert_eq!(
        checks(&mut api, "Order"),
        vec![
            managed("Order_amount_check", "amount > 0 AND amount <= \"limit\"", true),
            managed("Order_status_check", "status IN ('open', 'closed')", true),
        ]
    );

    api.raw_cmd(r#"INSERT INTO "Order" (id, amount, "limit", status) VALUES (1, 5, 10, 'open')"#);
    let violation = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        api.raw_cmd(r#"INSERT INTO "Order" (id, amount, "limit", status) VALUES (2, 5, 10, 'lost')"#)
    }));
    assert!(violation.is_err(), "the status check did not reject a row");

    // PostgreSQL rewrites the expressions; the diff compares the schema's text with the comment.
    api.schema_push_w_datasource(ORDER)
        .send()
        .assert_green()
        .assert_no_steps();
}

#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn changing_an_expression_recreates_the_check(mut api: TestApi) {
    api.schema_push_w_datasource(ORDER).send().assert_green();

    let changed = ORDER.replace("status IN ('open', 'closed')", "status IN ('open', 'closed', 'held')");
    api.schema_push_w_datasource(&changed)
        .send()
        .assert_green()
        .assert_has_executed_steps();

    assert_eq!(
        checks(&mut api, "Order")[1],
        managed("Order_status_check", "status IN ('open', 'closed', 'held')", true)
    );
    api.schema_push_w_datasource(&changed)
        .send()
        .assert_green()
        .assert_no_steps();
}

#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn not_valid_skips_existing_rows_and_removing_it_validates(mut api: TestApi) {
    let without = r#"
        model Order {
            id     Int    @id
            amount Int
        }
    "#;
    let not_valid = r#"
        model Order {
            id     Int    @id
            amount Int

            @@check(raw("amount > 0"), map: "Order_amount_check", notValid: true)
        }
    "#;
    let valid = not_valid.replace(", notValid: true", "");

    api.schema_push_w_datasource(without).send().assert_green();
    api.raw_cmd(r#"INSERT INTO "Order" (id, amount) VALUES (1, -1)"#);

    // NOT VALID: the existing row is not checked.
    api.schema_push_w_datasource(not_valid).send().assert_green();
    assert_eq!(
        checks(&mut api, "Order"),
        vec![managed("Order_amount_check", "amount > 0", false)]
    );
    api.schema_push_w_datasource(not_valid)
        .send()
        .assert_green()
        .assert_no_steps();

    // Removing notValid validates (after the offending row is fixed).
    api.raw_cmd(r#"UPDATE "Order" SET amount = 1"#);
    api.schema_push_w_datasource(&valid)
        .send()
        .assert_green()
        .assert_has_executed_steps();
    assert_eq!(
        checks(&mut api, "Order"),
        vec![managed("Order_amount_check", "amount > 0", true)]
    );

    // A validated constraint satisfies notValid: true.
    api.schema_push_w_datasource(not_valid)
        .send()
        .assert_green()
        .assert_no_steps();
}

#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn hand_written_checks_are_left_alone_and_can_be_adopted(mut api: TestApi) {
    let plain = r#"
        model Order {
            id     Int @id
            amount Int
            limit  Int
        }
    "#;

    api.schema_push_w_datasource(plain).send().assert_green();
    api.raw_cmd(r#"ALTER TABLE "Order" ADD CONSTRAINT "hand_amount" CHECK (amount >= 0)"#);
    api.raw_cmd(r#"ALTER TABLE "Order" ADD CONSTRAINT "hand_limit" CHECK ("limit" >= 0)"#);

    // Not declared: kept, untouched.
    api.schema_push_w_datasource(plain)
        .send()
        .assert_green()
        .assert_no_steps();
    assert_eq!(checks(&mut api, "Order").len(), 2);

    // Declared by name: recreated once as managed, then stable. The other one stays unmanaged.
    let adopted = r#"
        model Order {
            id     Int @id
            amount Int
            limit  Int

            @@check(raw("amount >= 0"), map: "hand_amount")
        }
    "#;
    api.schema_push_w_datasource(adopted)
        .send()
        .assert_green()
        .assert_has_executed_steps();
    assert_eq!(
        checks(&mut api, "Order"),
        vec![
            managed("hand_amount", "amount >= 0", true),
            ("hand_limit".to_owned(), true, None)
        ]
    );
    api.schema_push_w_datasource(adopted)
        .send()
        .assert_green()
        .assert_no_steps();

    // Removed from the schema: the managed one is dropped, the hand-written one stays.
    api.schema_push_w_datasource(plain).send().assert_green();
    assert_eq!(checks(&mut api, "Order"), vec![("hand_limit".to_owned(), true, None)]);
}

#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn recreating_a_column_keeps_the_checks_of_its_table(mut api: TestApi) {
    let before = r#"
        model Order {
            id     Int  @id
            amount Int
            tags   Int?

            @@check(raw("amount > 0 OR tags IS NULL"), map: "Order_amount_check")
        }
    "#;
    // Int? to Int[] drops and recreates the column, which drops the constraint in PostgreSQL.
    let after = before.replace("tags   Int?", "tags   Int[]");

    // The check is dropped before the column change and added after it.
    let datamodels = [before, after.as_str()].map(|dm| api.datamodel_with_provider(dm));
    let migration = api.connector_diff(
        DiffTarget::Datamodel(
            vec![("schema.prisma".to_string(), datamodels[0].as_str().into())],
            &NoExtensionTypes,
        ),
        DiffTarget::Datamodel(
            vec![("schema.prisma".to_string(), datamodels[1].as_str().into())],
            &NoExtensionTypes,
        ),
        None,
    );
    let position = |needle: &str| {
        migration
            .find(needle)
            .unwrap_or_else(|| panic!("no {needle} in {migration}"))
    };
    assert!(
        position("-- DropCheckConstraint") < position("-- AlterTable"),
        "{migration}"
    );
    assert!(
        position("DROP COLUMN \"tags\"") < position("-- AddCheckConstraint"),
        "{migration}"
    );

    api.schema_push_w_datasource(before).send().assert_green();
    api.schema_push_w_datasource(&after)
        .force(true)
        .send()
        .assert_has_executed_steps();
    assert_eq!(
        checks(&mut api, "Order"),
        vec![managed("Order_amount_check", "amount > 0 OR tags IS NULL", true)]
    );
    api.schema_push_w_datasource(&after)
        .send()
        .assert_green()
        .assert_no_steps();
}

#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn models_with_checks_can_be_added_and_removed(mut api: TestApi) {
    let one = r#"
        model A {
            id Int @id
            n  Int

            @@check(raw("n > 0"), map: "A_n_check")
        }
    "#;
    let two = format!(
        "{one}\n{}",
        r#"
        model B {
            id Int @id
            m  Int

            @@check(raw("m < 10"), map: "B_m_check")
        }
    "#
    );

    api.schema_push_w_datasource(one).send().assert_green();
    api.schema_push_w_datasource(&two).send().assert_green();
    assert_eq!(checks(&mut api, "B"), vec![managed("B_m_check", "m < 10", true)]);
    api.schema_push_w_datasource(&two)
        .send()
        .assert_green()
        .assert_no_steps();

    api.schema_push_w_datasource(one).force(true).send().assert_executable();
    assert_eq!(checks(&mut api, "A"), vec![managed("A_n_check", "n > 0", true)]);
    api.schema_push_w_datasource(one)
        .send()
        .assert_green()
        .assert_no_steps();
}
