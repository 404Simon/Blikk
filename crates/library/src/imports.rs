use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use blikk_core::fingerprint::Fingerprint;
use blikk_core::import::{AlbumChoice, Device};
use blikk_core::item::{AlbumId, LibraryId};
use blikk_core::scanned::Scanned;
use blikk_core::timeline::Change;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use crate::reconcile::{Found, Known};
use crate::store::{Result, Store, add_file, bytes, finish, known, path, stem, visible};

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
pub struct Imported {
    pub original: Original,
    pub file: Known,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copied {
    pub original: Original,
    pub file: PathBuf,
    pub fingerprint: Fingerprint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub file: Known,
    pub fingerprint: Option<Fingerprint>,
}

pub type Candidates = HashMap<u64, Vec<Candidate>>;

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
    Copied {
        original,
        file,
        fingerprint,
    }: &Copied,
) -> rusqlite::Result<()> {
    transaction
        .prepare_cached(
            "UPDATE files SET fingerprint = ?3
             WHERE library = ?1 AND path = ?2 AND fingerprint IS NULL",
        )?
        .execute(params![import.library.0, bytes(file), fingerprint.0])?;
    transaction
        .prepare_cached(
            "INSERT OR REPLACE INTO imported (library, device, path, bytes, modified, file)
                 VALUES (?1, ?2, ?3, ?4, ?5,
                     (SELECT id FROM files WHERE library = ?1 AND path = ?6))",
        )?
        .execute(params![
            import.library.0,
            import.device.to_string(),
            bytes(&original.path),
            original.bytes.cast_signed(),
            original.modified,
            bytes(file)
        ])?;
    Ok(())
}

fn dequeue(connection: &Connection, queued: &Queued) -> rusqlite::Result<usize> {
    connection
        .prepare_cached("DELETE FROM import_queue WHERE id = ?1")?
        .execute([queued.id])
}

impl Store {
    pub fn scanned(&self, device: &Device) -> Result<Option<Scanned>> {
        let mut query = self
            .connection
            .prepare_cached("SELECT path, is_scanned FROM scanned_folders WHERE device = ?1")?;
        let rules = query.query_map([device.to_string()], |row| {
            Ok((path(row.get(0)?), row.get(1)?))
        })?;
        let scanned = rules.collect::<rusqlite::Result<Scanned>>()?;
        Ok((!scanned.is_empty()).then_some(scanned))
    }

    pub fn set_scanned(&mut self, device: &Device, scanned: &Scanned) -> Result<()> {
        let device = device.to_string();
        let transaction = self.connection.transaction()?;
        transaction.execute("DELETE FROM scanned_folders WHERE device = ?1", [&device])?;
        for (folder, is_scanned) in scanned.rules() {
            transaction.execute(
                "INSERT INTO scanned_folders (device, path, is_scanned) VALUES (?1, ?2, ?3)",
                params![device, bytes(folder), is_scanned],
            )?;
        }
        Ok(transaction.commit()?)
    }

    pub fn imported(&self, import: &Import) -> Result<Vec<Imported>> {
        let mut query = self.connection.prepare_cached(
            "SELECT imported.path, imported.bytes, imported.modified,
                 files.id, files.path, files.bytes, files.modified, files.inode
             FROM imported JOIN files ON files.id = imported.file
             WHERE imported.library = ?1 AND imported.device = ?2",
        )?;
        let originals = query.query_map(
            params![import.library.0, import.device.to_string()],
            |row| {
                Ok(Imported {
                    original: Original {
                        path: path(row.get(0)?),
                        bytes: row.get::<_, i64>(1)?.cast_unsigned(),
                        modified: row.get(2)?,
                    },
                    file: known(row, 3)?,
                })
            },
        )?;
        Ok(originals.collect::<rusqlite::Result<_>>()?)
    }

    pub fn candidates(&self, library: LibraryId) -> Result<Candidates> {
        let mut query = self.connection.prepare_cached(
            "SELECT id, path, bytes, modified, inode, fingerprint FROM files WHERE library = ?1",
        )?;
        let mut candidates = Candidates::new();
        for candidate in query.query_map([library.0], |row| {
            Ok(Candidate {
                file: known(row, 0)?,
                fingerprint: row.get::<_, Option<_>>(5)?.map(Fingerprint),
            })
        })? {
            let candidate = candidate?;
            let of_size = candidates.entry(candidate.file.stamp.bytes).or_default();
            of_size.push(candidate);
        }
        Ok(candidates)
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
        copies: &[Copied],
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
        for copy in copies {
            remember(&transaction, import, copy)?;
        }
        dequeue(&transaction, queued)?;
        finish(transaction, &groups, before)
    }

    pub fn remember(&mut self, import: &Import, copies: &[Copied]) -> Result<()> {
        let transaction = self.connection.transaction()?;
        for copy in copies {
            remember(&transaction, import, copy)?;
        }
        transaction.commit()?;
        Ok(())
    }
}
