use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use blikk_core::fingerprint::Fingerprint;
use blikk_core::import::{AlbumChoice, Device};
use blikk_core::item::{AlbumId, LibraryId};
use blikk_core::timeline::Change;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use crate::reconcile::Found;
use crate::store::{Result, Store, add_file, bytes, finish, path, stem, visible};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Import {
    pub library: LibraryId,
    pub device: Device,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Original {
    pub path: PathBuf,
    pub bytes: u64,
    pub modified: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Queued {
    id: i64,
    pub path: PathBuf,
    pub folder: Option<PathBuf>,
    pub album: Option<AlbumId>,
}

fn queued(row: &Row) -> rusqlite::Result<Queued> {
    Ok(Queued {
        id: row.get(0)?,
        path: path(row.get(1)?),
        folder: row.get::<_, Option<_>>(2)?.map(path),
        album: row.get::<_, Option<_>>(3)?.map(AlbumId),
    })
}

fn remember(
    transaction: &Transaction,
    import: &Import,
    originals: &[Original],
) -> rusqlite::Result<()> {
    let device = import.device.to_string();
    for original in originals {
        transaction
            .prepare_cached(
                "INSERT OR REPLACE INTO imported (library, device, path, bytes, modified)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?
            .execute(params![
                import.library.0,
                device,
                bytes(&original.path),
                original.bytes.cast_signed(),
                original.modified
            ])?;
    }
    Ok(())
}

fn dequeue(connection: &Connection, queued: &Queued) -> rusqlite::Result<usize> {
    connection
        .prepare_cached("DELETE FROM import_queue WHERE id = ?1")?
        .execute([queued.id])
}

impl Store {
    pub fn imported(&self, import: &Import) -> Result<Vec<Original>> {
        let mut query = self.connection.prepare_cached(
            "SELECT path, bytes, modified FROM imported WHERE library = ?1 AND device = ?2",
        )?;
        let originals = query.query_map(
            params![import.library.0, import.device.to_string()],
            |row| {
                Ok(Original {
                    path: path(row.get(0)?),
                    bytes: row.get::<_, i64>(1)?.cast_unsigned(),
                    modified: row.get(2)?,
                })
            },
        )?;
        Ok(originals.collect::<rusqlite::Result<_>>()?)
    }

    pub fn fingerprints(&self, library: LibraryId) -> Result<HashMap<u64, HashSet<Fingerprint>>> {
        let mut query = self.connection.prepare_cached(
            "SELECT bytes, fingerprint FROM files
             WHERE library = ?1 AND fingerprint IS NOT NULL",
        )?;
        let mut fingerprints = HashMap::<_, HashSet<_>>::new();
        for file in query.query_map([library.0], |row| {
            Ok((
                row.get::<_, i64>(0)?.cast_unsigned(),
                Fingerprint(row.get(1)?),
            ))
        })? {
            let (bytes, fingerprint) = file?;
            fingerprints.entry(bytes).or_default().insert(fingerprint);
        }
        Ok(fingerprints)
    }

    pub fn twins(
        &self,
        library: LibraryId,
        size: u64,
        fingerprint: Fingerprint,
    ) -> Result<Vec<PathBuf>> {
        let mut query = self.connection.prepare_cached(
            "SELECT path FROM files WHERE library = ?1 AND bytes = ?2
             AND (fingerprint = ?3 OR fingerprint IS NULL) ORDER BY path",
        )?;
        let twins = query.query_map(
            params![library.0, size.cast_signed(), fingerprint.0],
            |row| row.get(0).map(path),
        )?;
        Ok(twins.collect::<rusqlite::Result<_>>()?)
    }

    pub fn enqueue(
        &mut self,
        import: &Import,
        paths: &[PathBuf],
        folder: Option<&Path>,
        album: Option<&AlbumChoice>,
    ) -> Result<()> {
        let transaction = self.connection.transaction()?;
        let album = match album {
            None => None,
            Some(AlbumChoice::Existing(album)) => Some(album.0),
            Some(AlbumChoice::New(name)) => {
                transaction.execute("INSERT INTO albums (name) VALUES (?1)", [name])?;
                Some(transaction.last_insert_rowid())
            }
        };
        for path in paths {
            transaction
                .prepare_cached(
                    "INSERT OR REPLACE INTO import_queue (library, device, path, folder, album)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )?
                .execute(params![
                    import.library.0,
                    import.device.to_string(),
                    bytes(path),
                    folder.map(bytes),
                    album
                ])?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn queue(&self, import: &Import) -> Result<Vec<Queued>> {
        let mut query = self.connection.prepare_cached(
            "SELECT id, path, folder, album FROM import_queue
             WHERE library = ?1 AND device = ?2 ORDER BY id",
        )?;
        let queue =
            query.query_map(params![import.library.0, import.device.to_string()], queued)?;
        Ok(queue.collect::<rusqlite::Result<_>>()?)
    }

    pub fn next_in_queue(&self, import: &Import) -> Result<Option<Queued>> {
        let next = self
            .connection
            .prepare_cached(
                "SELECT id, path, folder, album FROM import_queue
                 WHERE library = ?1 AND device = ?2 ORDER BY id LIMIT 1",
            )?
            .query_row(params![import.library.0, import.device.to_string()], queued)
            .optional()?;
        Ok(next)
    }

    pub fn dequeue(&mut self, queued: &Queued) -> Result<()> {
        dequeue(&self.connection, queued)?;
        Ok(())
    }

    pub fn clear_queue(&mut self, import: &Import) -> Result<()> {
        self.connection.execute(
            "DELETE FROM import_queue WHERE library = ?1 AND device = ?2",
            params![import.library.0, import.device.to_string()],
        )?;
        Ok(())
    }

    pub fn finish_import(
        &mut self,
        import: &Import,
        queued: &Queued,
        originals: &[Original],
        added: &[Found],
    ) -> Result<Change> {
        let transaction = self.connection.transaction()?;
        let groups: BTreeSet<_> = added
            .iter()
            .map(|found| (import.library.0, stem(&found.path)))
            .collect();
        let before = visible(&transaction, &groups)?;
        for found in added {
            add_file(&transaction, import.library, found)?;
            transaction
                .prepare_cached(
                    "INSERT OR IGNORE INTO album_files (album, file)
                     SELECT albums.id, files.id FROM albums, files
                     WHERE albums.id = ?1 AND files.library = ?2 AND files.path = ?3",
                )?
                .execute(params![
                    queued.album.map(|album| album.0),
                    import.library.0,
                    bytes(&found.path)
                ])?;
        }
        remember(&transaction, import, originals)?;
        dequeue(&transaction, queued)?;
        finish(transaction, &groups, before)
    }

    pub fn remember(&mut self, import: &Import, originals: &[Original]) -> Result<()> {
        let transaction = self.connection.transaction()?;
        remember(&transaction, import, originals)?;
        transaction.commit()?;
        Ok(())
    }
}
