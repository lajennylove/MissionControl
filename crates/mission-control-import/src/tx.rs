//! Per-item savepoints for the import (plan section 6, "Errors"). Every item of a pass runs inside
//! its own `SAVEPOINT`: when the item fails, the savepoint is rolled back and the item is reported
//! and skipped, and the rest of the run carries on. The whole run is one transaction (see
//! `run`), so a dry run can roll everything back at the end.
//!
//! `SAVEPOINT`, `ROLLBACK TO SAVEPOINT` and `RELEASE SAVEPOINT` are the same statements on SQLite,
//! MariaDB and PostgreSQL. Orbit's closure transaction cannot nest, so the item's savepoint is
//! made with these statements on the run's transaction.

use orbit_orm::{Error, Transaction, raw};

/// The savepoint every item uses. Items do not nest, so one name is enough.
const ITEM: &str = "wp2mc_item";

/// Starts the savepoint of one item.
///
/// # Errors
///
/// The database refused the statement.
pub async fn begin_item(tx: &mut Transaction) -> Result<(), Error> {
    raw::execute(&mut *tx, &format!("SAVEPOINT {ITEM}"), &[]).await?;
    Ok(())
}

/// Keeps the item's writes: releases its savepoint.
///
/// # Errors
///
/// The database refused the statement.
pub async fn finish_item(tx: &mut Transaction) -> Result<(), Error> {
    raw::execute(&mut *tx, &format!("RELEASE SAVEPOINT {ITEM}"), &[]).await?;
    Ok(())
}

/// Drops the item's writes: rolls back to its savepoint, then releases it, so the savepoint name
/// is free for the next item. PostgreSQL refuses every statement after a failed one until this
/// runs, which is why a failed item must always be abandoned, never ignored.
///
/// # Errors
///
/// The database refused the statement.
pub async fn abandon_item(tx: &mut Transaction) -> Result<(), Error> {
    raw::execute(&mut *tx, &format!("ROLLBACK TO SAVEPOINT {ITEM}"), &[]).await?;
    raw::execute(&mut *tx, &format!("RELEASE SAVEPOINT {ITEM}"), &[]).await?;
    Ok(())
}

/// Whether an error means the connection, the transaction or the database itself is gone, so the
/// run must stop: a dropped connection, an exhausted or closed pool, a deadlock that rolled the
/// whole transaction back, or a crashed worker. Any other error refuses only the item that caused
/// it.
pub fn stops_run(err: &Error) -> bool {
    match err {
        Error::Database(sqlx_err) => matches!(
            sqlx_err,
            sqlx::Error::Io(_)
                | sqlx::Error::PoolTimedOut
                | sqlx::Error::PoolClosed
                | sqlx::Error::WorkerCrashed
                | sqlx::Error::Tls(_)
        ),
        Error::Deadlock => true,
        _ => false,
    }
}
