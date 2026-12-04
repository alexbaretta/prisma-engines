//! Prisma Lossless fork (H-14, H-15): `dbgenerated` defaults that the database stores as a default
//! Prisma recognises (a sequence's `nextval`, `now()`) must diff as unchanged.

use sql_migration_tests::test_api::*;
use sql_schema_describer::DefaultValue;

const SHARED_SEQUENCE: &str = r#"CREATE SEQUENCE "shared_seq""#;

/// Whether a sequence with that name exists.
fn sequence_exists(api: &mut TestApi, name: &str) -> bool {
    let rows = api.query_raw(
        &format!("SELECT count(*)::int4 FROM pg_class WHERE relkind = 'S' AND relname = '{name}'"),
        &[],
    );
    rows.into_iter().next().unwrap().at(0).unwrap().as_integer().unwrap() == 1
}

// H-14: two tables numbered by one hand-made sequence through a dbgenerated nextval default.
#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn dbgenerated_nextval_on_a_shared_sequence_does_not_drift(api: TestApi) {
    let mut api = api;
    api.raw_cmd(SHARED_SEQUENCE);
    let dm = r#"
        model A {
            id Int @id @default(dbgenerated("nextval('shared_seq'::regclass)"))
        }

        model B {
            id BigInt @id @default(dbgenerated("nextval('shared_seq'::regclass)"))
        }
    "#;

    api.schema_push_w_datasource(dm).send().assert_green();
    api.schema_push_w_datasource(dm).send().assert_green().assert_no_steps();
    assert!(sequence_exists(&mut api, "shared_seq"));
}

// H-14: removing one table's default must not drop the sequence the other table still uses.
#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn removing_one_dbgenerated_nextval_default_keeps_the_shared_sequence(api: TestApi) {
    let mut api = api;
    api.raw_cmd(SHARED_SEQUENCE);
    let both = r#"
        model A {
            id Int @id @default(dbgenerated("nextval('shared_seq'::regclass)"))
        }

        model B {
            id Int @id @default(dbgenerated("nextval('shared_seq'::regclass)"))
        }
    "#;
    let only_b = r#"
        model A {
            id Int @id
        }

        model B {
            id Int @id @default(dbgenerated("nextval('shared_seq'::regclass)"))
        }
    "#;

    api.schema_push_w_datasource(both).send().assert_green();
    api.schema_push_w_datasource(only_b)
        .send()
        .assert_green()
        .assert_has_executed_steps();

    assert!(sequence_exists(&mut api, "shared_seq"));
    api.assert_schema()
        .assert_table("A", |table| table.assert_column("id", |col| col.assert_default(None)));
    api.assert_schema().assert_table("B", |table| {
        table.assert_column("id", |col| {
            col.assert_default(Some(DefaultValue::sequence("shared_seq")))
        })
    });
    api.schema_push_w_datasource(only_b)
        .send()
        .assert_green()
        .assert_no_steps();
}

// H-15: dbgenerated forms the database stores as `now()` / `CURRENT_TIMESTAMP`.
#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn dbgenerated_now_on_datetime_does_not_drift(api: TestApi) {
    let dm = r#"
        model A {
            id Int      @id
            a  DateTime @default(dbgenerated("now()"))
            b  DateTime @default(dbgenerated("(now())"))
            c  DateTime @default(dbgenerated("CURRENT_TIMESTAMP"))
            d  DateTime @default(dbgenerated("now()")) @db.Timestamptz(6)
        }
    "#;

    api.schema_push_w_datasource(dm).send().assert_green();
    api.schema_push_w_datasource(dm).send().assert_green().assert_no_steps();
}

// H-15: an expression that is not the bare clock is still compared as before.
#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn a_changed_dbgenerated_datetime_expression_is_still_a_change(api: TestApi) {
    let before = r#"
        model A {
            id Int      @id
            a  DateTime @default(dbgenerated("now()"))
        }
    "#;
    let after = r#"
        model A {
            id Int      @id
            a  DateTime @default(dbgenerated("(now() + '1 day'::interval)"))
        }
    "#;

    api.schema_push_w_datasource(before).send().assert_green();
    api.schema_push_w_datasource(after)
        .send()
        .assert_green()
        .assert_has_executed_steps();
}
