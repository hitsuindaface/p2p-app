use rusqlite::params;

use super::error::StorageError;
use super::{Store, now_ms};

impl Store {
    /// Oldest first, so the default relay stays on top.
    pub fn relays(&self) -> Result<Vec<String>, StorageError> {
        let mut stmt = self
            .conn
            .prepare("SELECT addr FROM relays ORDER BY added_at, addr")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Adding one that is already there changes nothing.
    pub fn add_relay(&self, addr: &str) -> Result<(), StorageError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO relays (addr, added_at) VALUES (?1, ?2)",
            params![addr, now_ms()],
        )?;
        Ok(())
    }

    pub fn remove_relay(&self, addr: &str) -> Result<(), StorageError> {
        self.conn
            .execute("DELETE FROM relays WHERE addr = ?1", [addr])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_util;

    #[test]
    fn default_relay_then_add_and_remove() {
        let (_dir, store) = test_util::store();
        let default = "/dns4/p2p.luddes.dev/tcp/47802";
        assert_eq!(store.relays().unwrap(), [default]);
        store
            .add_relay("/dns4/relay.example.com/tcp/47802")
            .unwrap();
        store
            .add_relay("/dns4/relay.example.com/tcp/47802")
            .unwrap();
        assert_eq!(
            store.relays().unwrap(),
            [default, "/dns4/relay.example.com/tcp/47802"]
        );
        store.remove_relay(default).unwrap();
        assert_eq!(
            store.relays().unwrap(),
            ["/dns4/relay.example.com/tcp/47802"]
        );
    }
}
