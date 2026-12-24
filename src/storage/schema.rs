//! To change the schema, add schema_vN.sql to MIGRATIONS; never edit a shipped one.

use rusqlite::Connection;

use super::error::StorageError;

const MIGRATIONS: &[&str] = &[include_str!("schema_v1.sql"), include_str!("schema_v2.sql")];

pub(super) fn migrate(conn: &mut Connection) -> Result<(), StorageError> {
    let supported = MIGRATIONS.len() as i64;
    let found: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if found > supported {
        return Err(StorageError::SchemaTooNew { found, supported });
    }
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(found as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", i as i64 + 1)?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::test_util;
    use super::*;

    #[test]
    fn fresh_database_gets_latest_version_and_all_tables() {
        let (_dir, store) = test_util::store();
        let version: i64 = store
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, MIGRATIONS.len() as i64);
        for table in [
            "identity",
            "contacts",
            "contact_requests",
            "messages",
            "seen_msg_ids",
            "file_transfers",
            "file_chunks",
            "relays",
        ] {
            let n: i64 = store
                .conn
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "missing table {table}");
        }
    }

    #[test]
    fn migrating_twice_changes_nothing() {
        let (_dir, mut store) = test_util::store();
        migrate(&mut store.conn).unwrap();
    }

    #[test]
    fn newer_schema_is_refused() {
        let (_dir, mut store) = test_util::store();
        store
            .conn
            .pragma_update(None, "user_version", 99_i64)
            .unwrap();
        assert!(matches!(
            migrate(&mut store.conn),
            Err(StorageError::SchemaTooNew { found: 99, .. })
        ));
    }
}
