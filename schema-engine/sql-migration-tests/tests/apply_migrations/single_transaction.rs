//! Prisma Lossless fork: `applyMigrations` with `singleTransaction`
//! (`migrate deploy --single-transaction`).

use indoc::indoc;
use pretty_assertions::assert_eq;
use quaint::prelude::ResultSet;
use schema_core::schema_connector::migrations_directory::Migrations;
use sql_migration_tests::{test_api::*, utils::list_migrations};
use tempfile::TempDir;
use user_facing_errors::{
    UserFacingError,
    schema_engine::{
        SingleTransactionMigrationFailed, SingleTransactionMigrationRefused, SingleTransactionUnsupportedProvider,
    },
};

/// Writes `<dir>/<name>/migration.sql`. Names start with a 14-digit timestamp
/// and an underscore, which `assert_applied_migrations` strips.
fn write_migration(dir: &TempDir, name: &str, script: &str) {
    let migration_dir = dir.path().join(name);
    std::fs::create_dir_all(&migration_dir).unwrap();
    std::fs::write(migration_dir.join("migration.sql"), script).unwrap();
}

fn public_tables(api: &mut TestApi) -> Vec<String> {
    let rows = api.query_raw(
        "SELECT table_name::text FROM information_schema.tables \
         WHERE table_schema = 'public' ORDER BY table_name",
        &[],
    );
    strings(rows, "table_name")
}

fn strings(rows: ResultSet, column: &str) -> Vec<String> {
    rows.into_iter()
        .map(|row| row.get(column).unwrap().to_string().unwrap())
        .collect()
}

const CREATE_A: &str = "CREATE TABLE \"A\" (id INTEGER PRIMARY KEY);\n";
const CREATE_B: &str = "CREATE TABLE \"B\" (id INTEGER PRIMARY KEY);\nINSERT INTO \"B\" (id) VALUES (1);\n";

#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn single_transaction_applies_all_pending_migrations(mut api: TestApi) {
    let dir = api.create_migrations_directory();
    write_migration(&dir, "20240101000001_create_a", CREATE_A);
    write_migration(&dir, "20240101000002_create_b", CREATE_B);

    api.apply_migrations(&dir)
        .single_transaction()
        .send_sync()
        .assert_applied_migrations(&["create_a", "create_b"]);

    assert_eq!(public_tables(&mut api), ["A", "B", "_prisma_migrations"]);

    let rows = api.query_raw(
        "SELECT migration_name, checksum, applied_steps_count, \
         (finished_at IS NOT NULL) AS finished, logs IS NULL AS no_logs \
         FROM _prisma_migrations ORDER BY migration_name",
        &[],
    );
    let migrations = Migrations::from_migration_list(&list_migrations(dir.path()).unwrap());
    assert_eq!(rows.len(), 2);
    for (row, directory) in rows.into_iter().zip(&migrations.migration_directories) {
        assert_eq!(
            row.get("migration_name").unwrap().to_string().unwrap(),
            directory.migration_name()
        );
        assert_eq!(row.get("applied_steps_count").unwrap().as_integer(), Some(1));
        assert_eq!(row.get("finished").unwrap().as_bool(), Some(true));
        assert_eq!(row.get("no_logs").unwrap().as_bool(), Some(true));
        let checksum = row.get("checksum").unwrap().to_string().unwrap();
        assert!(
            directory.matches_checksum(&checksum).unwrap(),
            "checksum of the original file"
        );
    }

    // Nothing left to apply.
    api.apply_migrations(&dir)
        .single_transaction()
        .send_sync()
        .assert_applied_migrations(&[]);
}

#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn single_transaction_applies_only_pending_migrations(mut api: TestApi) {
    let dir = api.create_migrations_directory();
    write_migration(&dir, "20240101000001_create_a", CREATE_A);
    api.apply_migrations(&dir)
        .send_sync()
        .assert_applied_migrations(&["create_a"]);

    write_migration(&dir, "20240101000002_create_b", CREATE_B);
    api.apply_migrations(&dir)
        .single_transaction()
        .send_sync()
        .assert_applied_migrations(&["create_b"]);

    assert_eq!(public_tables(&mut api), ["A", "B", "_prisma_migrations"]);
}

#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn single_transaction_rolls_back_everything_when_a_statement_fails(mut api: TestApi) {
    let dir = api.create_migrations_directory();
    write_migration(&dir, "20240101000001_create_a", CREATE_A);
    write_migration(&dir, "20240101000002_create_b", CREATE_B);
    write_migration(
        &dir,
        "20240101000003_broken",
        "CREATE TABLE \"C\" (id INTEGER PRIMARY KEY);\nINSERT INTO \"Missing\" (id) VALUES (1);\n",
    );

    let error = api
        .apply_migrations(&dir)
        .single_transaction()
        .send_unwrap_err()
        .to_user_facing()
        .unwrap_known();

    assert_eq!(error.error_code, SingleTransactionMigrationFailed::ERROR_CODE);
    assert!(error.message.contains("nothing was applied"), "{}", error.message);
    assert!(
        error
            .message
            .contains("Migration name: 20240101000003_broken\n\nStatement 2: INSERT INTO \"Missing\" (id) VALUES (1)"),
        "{}",
        error.message
    );
    assert!(
        error.message.contains("Database error code: 42P01"),
        "{}",
        error.message
    );

    // No table from any migration, and no migrations table created by this run.
    assert_eq!(public_tables(&mut api), Vec::<String>::new());
}

#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn single_transaction_failure_leaves_existing_history_untouched(mut api: TestApi) {
    let dir = api.create_migrations_directory();
    write_migration(&dir, "20240101000001_create_a", CREATE_A);
    api.apply_migrations(&dir)
        .send_sync()
        .assert_applied_migrations(&["create_a"]);

    write_migration(&dir, "20240101000002_create_b", CREATE_B);
    write_migration(&dir, "20240101000003_broken", "SELECT (^.^)_n;\n");

    let error = api
        .apply_migrations(&dir)
        .single_transaction()
        .send_unwrap_err()
        .to_user_facing()
        .unwrap_known();
    assert_eq!(error.error_code, SingleTransactionMigrationFailed::ERROR_CODE);

    assert_eq!(public_tables(&mut api), ["A", "_prisma_migrations"]);
    let names = strings(
        api.query_raw("SELECT migration_name FROM _prisma_migrations ORDER BY 1", &[]),
        "migration_name",
    );
    assert_eq!(names, ["20240101000001_create_a"]);
}

#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn single_transaction_refuses_a_script_before_any_write(mut api: TestApi) {
    let dir = api.create_migrations_directory();
    write_migration(&dir, "20240101000001_create_a", CREATE_A);
    write_migration(
        &dir,
        "20240101000002_index",
        "CREATE INDEX CONCURRENTLY \"A_id_idx\" ON \"A\" (id);\n",
    );

    let error = api
        .apply_migrations(&dir)
        .single_transaction()
        .send_unwrap_err()
        .to_user_facing()
        .unwrap_known();

    assert_eq!(error.error_code, SingleTransactionMigrationRefused::ERROR_CODE);
    assert_eq!(
        error.message,
        "Migration `20240101000002_index` cannot be applied in a single transaction: statement 1 \
         (`CREATE INDEX CONCURRENTLY \"A_id_idx\" ON \"A\" (id)`) was refused because PostgreSQL cannot run it \
         inside a transaction block. Nothing was applied. Change the migration, or apply the migrations without \
         single-transaction mode."
    );
    assert_eq!(public_tables(&mut api), Vec::<String>::new());
}

#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn single_transaction_refuses_a_stray_commit(mut api: TestApi) {
    let dir = api.create_migrations_directory();
    write_migration(&dir, "20240101000001_create_a", CREATE_A);
    write_migration(
        &dir,
        "20240101000002_stray",
        "CREATE TABLE \"B\" (id INTEGER);\nCOMMIT;\n",
    );

    let error = api
        .apply_migrations(&dir)
        .single_transaction()
        .send_unwrap_err()
        .to_user_facing()
        .unwrap_known();

    assert_eq!(error.error_code, SingleTransactionMigrationRefused::ERROR_CODE);
    assert!(error.message.contains("statement 2 (`COMMIT`)"), "{}", error.message);
    assert!(
        error.message.contains("without a matching `BEGIN`"),
        "{}",
        error.message
    );
    assert_eq!(public_tables(&mut api), Vec::<String>::new());
}

#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn single_transaction_applies_a_whole_file_wrapper(mut api: TestApi) {
    let dir = api.create_migrations_directory();
    write_migration(
        &dir,
        "20240101000001_wrapped",
        "BEGIN;\nCREATE TABLE \"A\" (id INTEGER PRIMARY KEY);\nCOMMIT;\n",
    );
    write_migration(&dir, "20240101000002_create_b", CREATE_B);

    api.apply_migrations(&dir)
        .single_transaction()
        .send_sync()
        .assert_applied_migrations(&["wrapped", "create_b"]);

    assert_eq!(public_tables(&mut api), ["A", "B", "_prisma_migrations"]);

    // The stored checksum is the one of the original file, wrapper included.
    let checksum = strings(
        api.query_raw(
            "SELECT checksum FROM _prisma_migrations WHERE migration_name = '20240101000001_wrapped'",
            &[],
        ),
        "checksum",
    );
    let migrations = Migrations::from_migration_list(&list_migrations(dir.path()).unwrap());
    assert!(
        migrations.migration_directories[0]
            .matches_checksum(&checksum[0])
            .unwrap()
    );
}

#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn single_transaction_applies_the_generated_enum_wrapper(mut api: TestApi) {
    let dir = api.create_migrations_directory();
    write_migration(
        &dir,
        "20240101000001_init",
        indoc! {r#"
            CREATE TYPE "Role" AS ENUM ('USER', 'ADMIN', 'GUEST');
            CREATE TABLE "User" ("id" INTEGER PRIMARY KEY, "role" "Role" NOT NULL);
        "#},
    );
    // As Prisma generates for removing an enum value.
    write_migration(
        &dir,
        "20240101000002_alter_enum",
        indoc! {r#"
            -- AlterEnum
            BEGIN;
            CREATE TYPE "Role_new" AS ENUM ('USER', 'ADMIN');
            ALTER TABLE "User" ALTER COLUMN "role" TYPE "Role_new" USING ("role"::text::"Role_new");
            ALTER TYPE "Role" RENAME TO "Role_old";
            ALTER TYPE "Role_new" RENAME TO "Role";
            DROP TYPE "public"."Role_old";
            COMMIT;
        "#},
    );

    api.apply_migrations(&dir)
        .single_transaction()
        .send_sync()
        .assert_applied_migrations(&["init", "alter_enum"]);

    let values = strings(
        api.query_raw(
            "SELECT enumlabel::text FROM pg_enum JOIN pg_type ON pg_type.oid = enumtypid \
             WHERE typname = 'Role' ORDER BY enumsortorder",
            &[],
        ),
        "enumlabel",
    );
    assert_eq!(values, ["USER", "ADMIN"]);
}

#[test_connector(tags(Postgres), exclude(CockroachDb))]
fn single_transaction_reports_a_non_empty_uninitialized_database_and_applies_nothing(mut api: TestApi) {
    api.raw_cmd("CREATE TABLE \"Existing\" (id INTEGER)");
    let dir = api.create_migrations_directory();
    write_migration(&dir, "20240101000001_create_a", CREATE_A);

    let error = api
        .apply_migrations(&dir)
        .single_transaction()
        .send_unwrap_err()
        .to_user_facing()
        .unwrap_known();

    assert_eq!(error.error_code, "P3005");
    assert_eq!(public_tables(&mut api), ["Existing"]);
}

#[test_connector(tags(Sqlite, Mysql, Mssql, CockroachDb))]
fn single_transaction_is_refused_for_other_providers_before_any_write(api: TestApi) {
    let dir = api.create_migrations_directory();
    write_migration(&dir, "20240101000001_create_a", CREATE_A);

    let error = api
        .apply_migrations(&dir)
        .single_transaction()
        .send_unwrap_err()
        .to_user_facing()
        .unwrap_known();

    assert_eq!(error.error_code, SingleTransactionUnsupportedProvider::ERROR_CODE);
    assert!(
        error
            .message
            .starts_with("Applying migrations in a single transaction is supported only for PostgreSQL, not for `"),
        "{}",
        error.message
    );
    api.assert_schema().assert_tables_count(0);
}
