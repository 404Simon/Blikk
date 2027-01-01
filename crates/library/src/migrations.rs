use rusqlite::Connection;

use crate::store::{Error, Result};

const MIGRATIONS: [&str; 1] = [include_str!("../migrations/0001_index.sql")];

pub(crate) fn migrate(connection: &mut Connection) -> Result<()> {
    run(connection, &MIGRATIONS)
}

fn run(connection: &mut Connection, migrations: &[&str]) -> Result<()> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS migrations (version INTEGER PRIMARY KEY, script TEXT NOT NULL) STRICT",
    )?;
    let applied = connection
        .prepare("SELECT script FROM migrations ORDER BY version")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    let pending = migrations.get(applied.len()..).ok_or(Error::Newer)?;
    if applied.iter().zip(migrations).any(|(old, new)| old != new) {
        return Err(Error::Edited);
    }
    for migration in pending {
        let transaction = connection.transaction()?;
        transaction.execute_batch(migration)?;
        transaction.execute("INSERT INTO migrations (script) VALUES (?1)", [migration])?;
        transaction.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BROKEN: &str = "CREATE TABLE b (x); CREATE TABLE a (x);";
    const TABLE: &str = "CREATE TABLE a (x); INSERT INTO a VALUES (1);";
    const COLUMN: &str = "ALTER TABLE a ADD COLUMN y DEFAULT 2;";

    fn version(connection: &Connection) -> i64 {
        connection
            .query_row("SELECT count(*) FROM migrations", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn an_older_index_gets_only_the_missing_migrations_and_keeps_its_rows() {
        let mut connection = Connection::open_in_memory().unwrap();
        run(&mut connection, &[TABLE]).unwrap();
        run(&mut connection, &[TABLE, COLUMN]).unwrap();
        run(&mut connection, &[TABLE, COLUMN]).unwrap();

        let row: (i64, i64) = connection
            .query_row("SELECT x, y FROM a", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!(row, (1, 2));
        assert_eq!(version(&connection), 2);
    }

    #[test]
    fn a_failed_migration_leaves_the_index_as_it_was() {
        let mut connection = Connection::open_in_memory().unwrap();

        assert!(run(&mut connection, &[TABLE, BROKEN]).is_err());

        assert_eq!(version(&connection), 1);
        assert!(connection.prepare("SELECT * FROM b").is_err());
    }

    #[test]
    fn an_index_from_a_newer_version_is_refused() {
        let mut connection = Connection::open_in_memory().unwrap();
        run(&mut connection, &[TABLE, COLUMN]).unwrap();

        assert!(matches!(run(&mut connection, &[TABLE]), Err(Error::Newer)));
    }

    #[test]
    fn an_index_made_by_an_edited_migration_is_refused() {
        let mut connection = Connection::open_in_memory().unwrap();
        run(&mut connection, &[TABLE]).unwrap();

        assert!(matches!(
            run(&mut connection, &[COLUMN]),
            Err(Error::Edited)
        ));
    }
}
