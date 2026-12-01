//! Prisma Lossless fork: applies pending migrations and their history rows in
//! one PostgreSQL transaction (`migrate deploy --single-transaction`).
//!
//! Every pending script is scanned before the first write (see
//! `flavour::postgres::single_transaction_script`). Then, on the connector's
//! single connection: `BEGIN`; initialize the migrations table (created inside
//! the transaction if missing); for each migration record it as started (with
//! the checksum of the original file), run its prepared statements as is, and
//! record it as finished; `COMMIT`. On any failure the transaction is rolled
//! back and no failed-step row is written, so nothing is left behind.

use crate::SqlSchemaConnector;
use schema_connector::{
    ConnectorError, ConnectorResult, Namespaces, SchemaConnector, SchemaFilter, SingleTransactionMigration,
};
use user_facing_errors::schema_engine::SingleTransactionUnsupportedProvider;

pub(crate) async fn apply_migrations_in_single_transaction(
    connector: &mut SqlSchemaConnector,
    migrations: &[SingleTransactionMigration<'_>],
    namespaces: Option<Namespaces>,
    filters: SchemaFilter,
) -> ConnectorResult<Vec<String>> {
    let provider = connector.connector_type();
    if provider != "postgresql" {
        return Err(ConnectorError::user_facing(SingleTransactionUnsupportedProvider {
            provider: provider.to_owned(),
        }));
    }

    postgres::apply(connector, migrations, namespaces, filters).await
}

#[cfg(not(any(feature = "postgresql", feature = "cockroachdb")))]
mod postgres {
    use super::*;

    pub(super) async fn apply(
        connector: &mut SqlSchemaConnector,
        _migrations: &[SingleTransactionMigration<'_>],
        _namespaces: Option<Namespaces>,
        _filters: SchemaFilter,
    ) -> ConnectorResult<Vec<String>> {
        Err(ConnectorError::user_facing(SingleTransactionUnsupportedProvider {
            provider: connector.connector_type().to_owned(),
        }))
    }
}

#[cfg(any(feature = "postgresql", feature = "cockroachdb"))]
mod postgres {
    use super::*;
    use crate::flavour::{
        StatementFailure,
        single_transaction_script::{PreparedStatement, prepare_single_transaction_script},
    };
    use schema_connector::MigrationPersistence;
    use user_facing_errors::schema_engine::{SingleTransactionMigrationFailed, SingleTransactionMigrationRefused};

    /// A failure after `BEGIN`.
    enum InTransactionError {
        /// The database rejected a statement (or the commit).
        Statement {
            location: String,
            failure: StatementFailure,
        },
        /// Any other error, reported as is after the rollback.
        Other(ConnectorError),
    }

    impl From<ConnectorError> for InTransactionError {
        fn from(error: ConnectorError) -> Self {
            InTransactionError::Other(error)
        }
    }

    pub(super) async fn apply(
        connector: &mut SqlSchemaConnector,
        migrations: &[SingleTransactionMigration<'_>],
        namespaces: Option<Namespaces>,
        filters: SchemaFilter,
    ) -> ConnectorResult<Vec<String>> {
        // Scan every pending script before any write.
        let prepared = migrations
            .iter()
            .map(|migration| {
                prepare_single_transaction_script(migration.script)
                    .map(|statements| (*migration, statements))
                    .map_err(|refusal| {
                        ConnectorError::user_facing(SingleTransactionMigrationRefused {
                            migration_name: migration.name.to_owned(),
                            statement_number: refusal.statement_number.to_string(),
                            statement: refusal.statement_excerpt,
                            reason: refusal.reason.to_string(),
                        })
                    })
            })
            .collect::<ConnectorResult<Vec<_>>>()?;

        connector.inner.raw_cmd("BEGIN").await?;

        let outcome = match apply_in_transaction(connector, &prepared, namespaces, filters).await {
            Ok(applied) => commit(connector).await.map(|()| applied),
            Err(error) => {
                if let Err(rollback_error) = connector.inner.raw_cmd("ROLLBACK").await {
                    // The connection is unusable; the database discards the
                    // transaction when the connection closes.
                    tracing::warn!(%rollback_error, "ROLLBACK after a failed single-transaction apply failed");
                }
                Err(error)
            }
        };

        outcome.map_err(|error| match error {
            InTransactionError::Statement { location, failure } => {
                ConnectorError::user_facing(SingleTransactionMigrationFailed {
                    failure_location: location,
                    database_error_code: failure.database_error_code,
                    database_error: failure.database_error,
                })
            }
            InTransactionError::Other(error) => error,
        })
    }

    async fn apply_in_transaction(
        connector: &mut SqlSchemaConnector,
        prepared: &[(SingleTransactionMigration<'_>, Vec<PreparedStatement<'_>>)],
        namespaces: Option<Namespaces>,
        filters: SchemaFilter,
    ) -> Result<Vec<String>, InTransactionError> {
        MigrationPersistence::initialize(connector, namespaces, filters).await?;

        let mut applied = Vec::with_capacity(prepared.len());
        for (migration, statements) in prepared {
            tracing::info!(
                script = migration.script,
                "Applying `{}` in a single transaction",
                migration.name
            );

            let migration_id = connector
                .record_migration_started(migration.name, migration.script)
                .await?;

            for statement in statements {
                if let Err(failure) = connector.inner.execute_prepared_statement(statement.text).await? {
                    return Err(InTransactionError::Statement {
                        location: format!(
                            "Migration name: {}\n\nStatement {}: {}",
                            migration.name,
                            statement.number,
                            statement.excerpt()
                        ),
                        failure,
                    });
                }
            }

            connector.record_successful_step(&migration_id).await?;
            connector.record_migration_finished(&migration_id).await?;
            applied.push(migration.name.to_owned());
        }
        Ok(applied)
    }

    /// A failed `COMMIT` ends the transaction without applying anything.
    async fn commit(connector: &mut SqlSchemaConnector) -> Result<(), InTransactionError> {
        match connector.inner.execute_prepared_statement("COMMIT").await? {
            Ok(()) => Ok(()),
            Err(failure) => Err(InTransactionError::Statement {
                location: "The transaction failed to commit.".to_owned(),
                failure,
            }),
        }
    }
}
