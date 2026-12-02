//! Prisma Lossless fork (H-8): `@@unique(nullsNotDistinct: true)` on PostgreSQL 15+ (older
//! servers and CockroachDB have no `NULLS NOT DISTINCT`).

use sql_migration_tests::test_api::*;

fn nulls_not_distinct(api: &mut TestApi, index: &str) -> bool {
    let rows = api.query_raw(
        &format!(
            "SELECT i.indnullsnotdistinct FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid WHERE c.relname = '{index}'"
        ),
        &[],
    );
    rows.into_iter()
        .next()
        .and_then(|row| row.at(0).and_then(|v| v.as_bool()))
        .unwrap_or_else(|| panic!("no index {index}"))
}

const WITH: &str = r#"
    model A {
        id Int     @id
        a  Int
        b  String?

        @@unique([a, b], nullsNotDistinct: true)
    }
"#;

const WITHOUT: &str = r#"
    model A {
        id Int     @id
        a  Int
        b  String?

        @@unique([a, b])
    }
"#;

#[test_connector(
    tags(Postgres),
    exclude(CockroachDb, Postgres9, Postgres11, Postgres12, Postgres13, Postgres14)
)]
fn nulls_not_distinct_unique_index_is_created_and_stable(mut api: TestApi) {
    api.schema_push_w_datasource(WITH).send().assert_green();
    assert!(nulls_not_distinct(&mut api, "A_a_b_key"));

    // The database rejects a second (1, NULL).
    api.raw_cmd(r#"INSERT INTO "A" (id, a, b) VALUES (1, 1, NULL)"#);
    let duplicate = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        api.raw_cmd(r#"INSERT INTO "A" (id, a, b) VALUES (2, 1, NULL)"#)
    }));
    assert!(duplicate.is_err(), "a second (1, NULL) was accepted");

    // Re-diffing the described database against the schema finds nothing to do.
    api.schema_push_w_datasource(WITH)
        .send()
        .assert_green()
        .assert_no_steps();
}

#[test_connector(
    tags(Postgres),
    exclude(CockroachDb, Postgres9, Postgres11, Postgres12, Postgres13, Postgres14)
)]
fn changing_nulls_not_distinct_recreates_the_index(mut api: TestApi) {
    api.schema_push_w_datasource(WITHOUT).send().assert_green();
    assert!(!nulls_not_distinct(&mut api, "A_a_b_key"));

    // Recreating a unique index carries the usual duplicate-values warning.
    let warning = "A unique constraint covering the columns `[a,b]` on the table `A` will be added. If there are existing duplicate values, this will fail.";

    api.schema_push_w_datasource(WITH)
        .force(true)
        .send()
        .assert_warnings(&[warning.into()])
        .assert_has_executed_steps();
    assert!(nulls_not_distinct(&mut api, "A_a_b_key"));

    api.schema_push_w_datasource(WITHOUT)
        .force(true)
        .send()
        .assert_warnings(&[warning.into()])
        .assert_has_executed_steps();
    assert!(!nulls_not_distinct(&mut api, "A_a_b_key"));
    api.schema_push_w_datasource(WITHOUT)
        .send()
        .assert_green()
        .assert_no_steps();
}

#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn nulls_not_distinct_migration_sql(mut api: TestApi) {
    let schema = r#"
        datasource db {
            provider = "postgresql"
        }

        model A {
            id Int     @id
            a  Int
            b  String?

            @@unique([a, b], nullsNotDistinct: true)
        }
    "#;

    let expected = expect_test::expect![[r#"
        -- CreateSchema
        CREATE SCHEMA IF NOT EXISTS "public";

        -- CreateTable
        CREATE TABLE "A" (
            "id" INTEGER NOT NULL,
            "a" INTEGER NOT NULL,
            "b" TEXT,

            CONSTRAINT "A_pkey" PRIMARY KEY ("id")
        );

        -- CreateIndex
        CREATE UNIQUE INDEX "A_a_b_key" ON "A"("a", "b") NULLS NOT DISTINCT;
    "#]];
    api.expect_sql_for_schema(schema, &expected);
}

#[test_connector(
    tags(Postgres),
    exclude(CockroachDb, Postgres9, Postgres11, Postgres12, Postgres13, Postgres14)
)]
fn single_field_nulls_not_distinct_unique_index_is_stable(mut api: TestApi) {
    let dm = r#"
        model A {
            id Int     @id
            c  String?

            @@unique([c], nullsNotDistinct: true)
        }
    "#;

    api.schema_push_w_datasource(dm).send().assert_green();
    assert!(nulls_not_distinct(&mut api, "A_c_key"));
    api.schema_push_w_datasource(dm).send().assert_green().assert_no_steps();
}
