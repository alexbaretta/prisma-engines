//! Prisma Lossless fork (H-14): `dbgenerated` defaults that the database stores as a default Prisma
//! recognises (a sequence's `nextval`) must diff as unchanged.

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
