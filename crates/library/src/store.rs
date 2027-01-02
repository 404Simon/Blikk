use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use blikk_core::item::{
    Album, AlbumId, Contents, Inspection, Item, ItemId, Kind, LibraryId, LocalTime, Place,
    Progress, Size, Subfolder, Thumbnail,
};
use blikk_core::timeline::Change;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use crate::class::Class;
use crate::migrations::migrate;
use crate::reconcile::{Found, Known, Plan, Stamp};
use crate::scope::Scopes;

const LONGEST_NAME: usize = 255;
const LONGEST_LIVE_PHOTO: i64 = 5_000;
const FAILED: i64 = -1;
const MISSING_CODEC: i64 = -2;
const ITEM: &str = "SELECT id, library, taken, width, height, class, milliseconds, thumbnail,
    motion IS NOT NULL OR EXISTS (SELECT 1 FROM files AS clip WHERE clip.leader = files.id AND clip.class = 2)
    FROM files WHERE leader IS NULL AND inspected = 1";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the index is broken: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("a newer version of Blikk wrote this index")]
    Newer,
    #[error("this index comes from a prerelease, remove it to start over")]
    Edited,
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredLibrary {
    pub id: LibraryId,
    pub name: String,
    pub place: Place,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub id: ItemId,
    pub path: PathBuf,
    pub stamp: Stamp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Files {
    pub library: LibraryId,
    pub path: PathBuf,
    pub clip: Option<PathBuf>,
    pub motion: Option<u64>,
    pub stamp: Stamp,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unfinished {
    pub files: u64,
    steps: u64,
}

impl Unfinished {
    #[must_use]
    pub const fn with_new(self, before: Self, now: Self) -> Self {
        Self {
            files: self.files + now.files.saturating_sub(before.files),
            steps: self.steps + now.steps.saturating_sub(before.steps),
        }
    }

    pub fn progress(self, left: Self) -> Progress {
        let total = self.files.max(left.files);
        let steps = self.steps.max(left.steps);
        let taken = steps - left.steps;
        Progress {
            done: (total * taken).checked_div(steps).unwrap_or(total),
            total,
        }
    }
}

pub struct Store {
    pub(crate) connection: Connection,
}

type Group = (i64, Vec<u8>);

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let mut connection = Connection::open(path)?;
        connection.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;",
        )?;
        migrate(&mut connection)?;
        Ok(Self { connection })
    }

    pub fn libraries(&self) -> Result<Vec<StoredLibrary>> {
        let mut query = self
            .connection
            .prepare_cached("SELECT id, name, volume, folder FROM libraries ORDER BY id")?;
        let libraries = query.query_map([], |row| {
            let folder = path(row.get(3)?);
            Ok(StoredLibrary {
                id: LibraryId(row.get(0)?),
                name: row.get(1)?,
                place: match row.get(2)? {
                    Some(volume) => Place::Drive { volume, folder },
                    None => Place::Folder(folder),
                },
            })
        })?;
        Ok(libraries.collect::<rusqlite::Result<_>>()?)
    }

    pub fn add_library(&mut self, name: &str, place: &Place) -> Result<LibraryId> {
        let (volume, folder) = match place {
            Place::Folder(folder) => (None, folder),
            Place::Drive { volume, folder } => (Some(volume), folder),
        };
        self.connection.execute(
            "INSERT INTO libraries (name, volume, folder) VALUES (?1, ?2, ?3)",
            params![name, volume, bytes(folder)],
        )?;
        Ok(LibraryId(self.connection.last_insert_rowid()))
    }

    pub fn ignore_drive(&mut self, volume: &str) -> Result<()> {
        self.connection.execute(
            "INSERT OR IGNORE INTO ignored_drives (volume) VALUES (?1)",
            [volume],
        )?;
        Ok(())
    }

    pub fn ignored_drives(&self) -> Result<HashSet<String>> {
        let mut query = self
            .connection
            .prepare_cached("SELECT volume FROM ignored_drives")?;
        let volumes = query.query_map([], |row| row.get(0))?;
        Ok(volumes.collect::<rusqlite::Result<_>>()?)
    }

    pub fn rename_library(&mut self, library: LibraryId, name: &str) -> Result<()> {
        self.connection.execute(
            "UPDATE libraries SET name = ?2 WHERE id = ?1",
            params![library.0, name],
        )?;
        Ok(())
    }

    pub fn forget_library(&mut self, library: LibraryId) -> Result<Change> {
        let transaction = self.connection.transaction()?;
        let removed = transaction
            .prepare_cached(
                "SELECT id FROM files WHERE library = ?1 AND leader IS NULL AND inspected = 1",
            )?
            .query_map([library.0], |row| row.get(0).map(ItemId))?
            .collect::<rusqlite::Result<_>>()?;
        transaction.execute("DELETE FROM libraries WHERE id = ?1", [library.0])?;
        transaction.commit()?;
        Ok(Change {
            upserted: Vec::new(),
            removed,
        })
    }

    pub fn known(&self, library: LibraryId, scopes: &Scopes) -> Result<Vec<Known>> {
        let mut query = self.connection.prepare_cached(
            "SELECT id, path, bytes, modified, inode FROM files
             WHERE library = ?1 AND (path = ?2 OR path > ?3 AND path < ?4)",
        )?;
        let mut all = Vec::new();
        for scope in scopes.iter() {
            let (start, end) = contents(scope);
            let known = query.query_map(params![library.0, bytes(scope), start, end], |row| {
                known(row, 0)
            })?;
            for known in known {
                all.push(known?);
            }
        }
        Ok(all)
    }

    pub fn apply(&mut self, library: LibraryId, plan: &Plan) -> Result<Change> {
        let transaction = self.connection.transaction()?;
        let mut groups = BTreeSet::new();
        let existing = plan
            .changed
            .iter()
            .map(|(id, _)| id)
            .chain(plan.moved.iter().map(|(id, _)| id))
            .chain(&plan.removed);
        for id in existing {
            groups.extend(group_of(&transaction, *id)?);
        }
        for path in plan
            .added
            .iter()
            .map(|found| &found.path)
            .chain(plan.moved.iter().map(|(_, path)| path))
        {
            groups.insert((library.0, stem(path)));
        }
        let before = visible(&transaction, &groups)?;

        for id in &plan.removed {
            transaction
                .prepare_cached("DELETE FROM files WHERE id = ?1")?
                .execute([id.0])?;
        }
        for (id, _) in &plan.moved {
            transaction
                .prepare_cached("UPDATE files SET path = CAST('?' || id AS BLOB) WHERE id = ?1")?
                .execute([id.0])?;
        }
        for (id, path) in &plan.moved {
            transaction
                .prepare_cached(
                    "UPDATE files SET path = ?2, stem = ?3, class = ?4,
                     inspected = inspected AND class = ?4,
                     thumbnail = CASE WHEN class = ?4 THEN thumbnail END WHERE id = ?1",
                )?
                .execute(params![id.0, bytes(path), stem(path), class(path)])?;
        }
        for (id, stamp) in &plan.changed {
            transaction
                .prepare_cached(
                    "UPDATE files SET bytes = ?2, modified = ?3, inode = ?4, inspected = 0,
                     fingerprint = NULL, thumbnail = NULL WHERE id = ?1",
                )?
                .execute(params![id.0, size(stamp), stamp.modified, inode(stamp)])?;
        }
        for found in &plan.added {
            add_file(&transaction, library, found)?;
        }

        finish(transaction, &groups, before)
    }

    pub fn to_inspect(&self, library: LibraryId, limit: u32) -> Result<Vec<Job>> {
        self.jobs(
            "SELECT id, path, bytes, modified, inode FROM files
             WHERE library = ?1 AND inspected = 0 ORDER BY modified DESC LIMIT ?2",
            library,
            limit,
        )
    }

    pub fn to_draw(&self, library: LibraryId, limit: u32) -> Result<Vec<Job>> {
        self.jobs(
            "SELECT id, path, bytes, modified, inode FROM files
             WHERE library = ?1 AND inspected = 1 AND thumbnail IS NULL AND leader IS NULL
             ORDER BY taken DESC LIMIT ?2",
            library,
            limit,
        )
    }

    pub fn unfinished(&self, library: LibraryId) -> Result<Unfinished> {
        let mut query = self.connection.prepare_cached(
            "SELECT (SELECT count(*) FROM files WHERE library = ?1 AND inspected = 0),
             (SELECT count(*) FROM files WHERE library = ?1 AND inspected = 1
                AND thumbnail IS NULL AND leader IS NULL)",
        )?;
        let (to_inspect, to_draw): (i64, i64) =
            query.query_row([library.0], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let (to_inspect, to_draw) = (to_inspect.cast_unsigned(), to_draw.cast_unsigned());
        Ok(Unfinished {
            files: to_inspect + to_draw,
            steps: to_inspect * 2 + to_draw,
        })
    }

    fn jobs(&self, query: &str, library: LibraryId, limit: u32) -> Result<Vec<Job>> {
        let mut query = self.connection.prepare_cached(query)?;
        let jobs = query.query_map(params![library.0, limit], |row| {
            Ok(Job {
                id: ItemId(row.get(0)?),
                path: path(row.get(1)?),
                stamp: stamp(row, 2)?,
            })
        })?;
        Ok(jobs.collect::<rusqlite::Result<_>>()?)
    }

    pub fn inspected(&mut self, results: &[(Job, Inspection)]) -> Result<Change> {
        let transaction = self.connection.transaction()?;
        let mut groups = BTreeSet::new();
        for (job, _) in results {
            groups.extend(group_of(&transaction, job.id)?);
        }
        let before = visible(&transaction, &groups)?;
        for (job, inspection) in results {
            transaction
                .prepare_cached(
                    "UPDATE files SET inspected = 1, taken = ?4, width = ?5, height = ?6,
                     milliseconds = ?7, motion = ?8, fingerprint = ?9
                     WHERE id = ?1 AND bytes = ?2 AND modified = ?3",
                )?
                .execute(params![
                    job.id.0,
                    size(&job.stamp),
                    job.stamp.modified,
                    inspection.taken.0,
                    inspection.size.map(|size| size.width),
                    inspection.size.map(|size| size.height),
                    inspection.milliseconds,
                    inspection.motion.map(u64::cast_signed),
                    inspection.fingerprint.map(|fingerprint| fingerprint.0),
                ])?;
        }
        finish(transaction, &groups, before)
    }

    pub fn drawn(&mut self, results: &[(Job, Thumbnail)]) -> Result<Change> {
        let transaction = self.connection.transaction()?;
        let mut groups = BTreeSet::new();
        for (job, _) in results {
            groups.extend(group_of(&transaction, job.id)?);
        }
        let before = visible(&transaction, &groups)?;
        for (job, thumbnail) in results {
            let thumbnail = match thumbnail {
                Thumbnail::Pending => None,
                Thumbnail::Ready { version } => Some(i64::from(*version)),
                Thumbnail::Failed => Some(FAILED),
                Thumbnail::MissingCodec => Some(MISSING_CODEC),
            };
            transaction
                .prepare_cached(
                    "UPDATE files SET thumbnail = ?4, inspected = ?4 < 0 OR width IS NOT NULL
                     WHERE id = ?1 AND bytes = ?2 AND modified = ?3",
                )?
                .execute(params![
                    job.id.0,
                    size(&job.stamp),
                    job.stamp.modified,
                    thumbnail
                ])?;
        }
        finish(transaction, &groups, before)
    }

    pub fn retry_missing_codecs(&mut self) -> Result<()> {
        self.connection.execute(
            "UPDATE files SET thumbnail = NULL WHERE thumbnail = ?1",
            [MISSING_CODEC],
        )?;
        Ok(())
    }

    pub fn versions(&self) -> Result<HashMap<ItemId, u32>> {
        let mut query = self
            .connection
            .prepare_cached("SELECT id, bytes, modified, inode FROM files")?;
        let versions = query.query_map([], |row| {
            Ok((ItemId(row.get(0)?), version(&stamp(row, 1)?)))
        })?;
        Ok(versions.collect::<rusqlite::Result<_>>()?)
    }

    pub fn thumbnails(&self, library: LibraryId) -> Result<Vec<(ItemId, u32)>> {
        let mut query = self.connection.prepare_cached(
            "SELECT id, thumbnail FROM files WHERE library = ?1 AND thumbnail >= 0",
        )?;
        let thumbnails =
            query.query_map([library.0], |row| Ok((ItemId(row.get(0)?), row.get(1)?)))?;
        Ok(thumbnails.collect::<rusqlite::Result<_>>()?)
    }

    pub fn forget_thumbnails(&mut self, items: &[ItemId]) -> Result<Change> {
        let transaction = self.connection.transaction()?;
        let mut groups = BTreeSet::new();
        for id in items {
            groups.extend(group_of(&transaction, *id)?);
        }
        let before = visible(&transaction, &groups)?;
        for id in items {
            transaction
                .prepare_cached("UPDATE files SET thumbnail = NULL WHERE id = ?1")?
                .execute([id.0])?;
        }
        finish(transaction, &groups, before)
    }

    pub fn items(&self) -> Result<Vec<Item>> {
        let mut query = self.connection.prepare_cached(ITEM)?;
        let items = query.query_map([], item)?;
        Ok(items.collect::<rusqlite::Result<_>>()?)
    }

    pub fn browse(&self, library: LibraryId, folder: &Path) -> Result<Contents> {
        let (start, end) = contents(folder);
        let mut query = self.connection.prepare_cached(
            "SELECT path, id, taken FROM files
             WHERE library = ?1 AND path > ?2 AND path < ?3 AND leader IS NULL AND inspected = 1
             ORDER BY path",
        )?;
        let mut rows = query.query(params![library.0, start, end])?;
        let mut items = Vec::new();
        let mut folders: Vec<(Subfolder, i64)> = Vec::new();
        while let Some(row) = rows.next()? {
            let id = ItemId(row.get(1)?);
            let taken = row.get(2)?;
            let path = row.get_ref(0)?.as_blob().map_err(rusqlite::Error::from)?;
            let inside = path.get(start.len()..).unwrap_or_default();
            let mut names = inside.splitn(2, |byte| *byte == b'/');
            let (Some(name), Some(_)) = (names.next(), names.next()) else {
                items.push(id);
                continue;
            };
            match folders.last_mut() {
                Some((folder, newest)) if bytes(&folder.name) == name => {
                    folder.items += 1;
                    if taken > *newest {
                        (folder.cover, *newest) = (id, taken);
                    }
                }
                _ => {
                    let name = self::path(name.to_vec());
                    let folder = Subfolder {
                        name,
                        items: 1,
                        cover: id,
                    };
                    folders.push((folder, taken));
                }
            }
        }
        let mut folders: Vec<_> = folders.into_iter().map(|(folder, _)| folder).collect();
        folders.sort_by_cached_key(|folder| folder.name.to_string_lossy().to_lowercase());
        Ok(Contents { folders, items })
    }

    pub fn files(&self, id: ItemId) -> Result<Option<Files>> {
        let files = self
            .connection
            .prepare_cached(
                "SELECT library, path, motion, bytes, modified, inode,
                 (SELECT path FROM files AS clip WHERE clip.leader = files.id AND clip.class = 2)
                 FROM files WHERE id = ?1",
            )?
            .query_row([id.0], |row| {
                Ok(Files {
                    library: LibraryId(row.get(0)?),
                    path: path(row.get(1)?),
                    motion: row.get::<_, Option<i64>>(2)?.map(i64::cast_unsigned),
                    stamp: stamp(row, 3)?,
                    clip: row.get::<_, Option<_>>(6)?.map(path),
                })
            })
            .optional()?;
        Ok(files)
    }

    pub fn albums(&self) -> Result<Vec<Album>> {
        let mut albums = self
            .connection
            .prepare_cached("SELECT id, name FROM albums ORDER BY name COLLATE NOCASE, id")?
            .query_map([], |row| {
                Ok(Album {
                    id: AlbumId(row.get(0)?),
                    name: row.get(1)?,
                    items: Vec::new(),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut query = self.connection.prepare_cached(
            "SELECT DISTINCT item.id FROM album_files JOIN files ON files.id = file
             JOIN files AS item ON item.id = coalesce(files.leader, files.id)
             WHERE album = ?1 AND item.inspected = 1 ORDER BY 1",
        )?;
        for album in &mut albums {
            album.items = query
                .query_map([album.id.0], |row| row.get(0).map(ItemId))?
                .collect::<rusqlite::Result<_>>()?;
        }
        Ok(albums)
    }

    pub fn create_album(&mut self, name: &str, items: &[ItemId]) -> Result<AlbumId> {
        let transaction = self.connection.transaction()?;
        transaction.execute("INSERT INTO albums (name) VALUES (?1)", [name])?;
        let album = AlbumId(transaction.last_insert_rowid());
        add_to_album(&transaction, album, items)?;
        transaction.commit()?;
        Ok(album)
    }

    pub fn rename_album(&mut self, album: AlbumId, name: &str) -> Result<()> {
        self.connection.execute(
            "UPDATE albums SET name = ?2 WHERE id = ?1",
            params![album.0, name],
        )?;
        Ok(())
    }

    pub fn delete_album(&mut self, album: AlbumId) -> Result<()> {
        self.connection
            .execute("DELETE FROM albums WHERE id = ?1", [album.0])?;
        Ok(())
    }

    pub fn add_to_album(&mut self, album: AlbumId, items: &[ItemId]) -> Result<()> {
        let transaction = self.connection.transaction()?;
        add_to_album(&transaction, album, items)?;
        transaction.commit()?;
        Ok(())
    }

    pub fn remove_from_album(&mut self, album: AlbumId, items: &[ItemId]) -> Result<()> {
        let transaction = self.connection.transaction()?;
        for item in items {
            transaction
                .prepare_cached(
                    "DELETE FROM album_files WHERE album = ?1
                     AND file IN (SELECT id FROM files WHERE id = ?2 OR leader = ?2)",
                )?
                .execute(params![album.0, item.0])?;
        }
        transaction.commit()?;
        Ok(())
    }
}

pub const fn version(stamp: &Stamp) -> u32 {
    let mixed = stamp
        .bytes
        .wrapping_mul(0x9e37_79b9_7f4a_7c15)
        .rotate_left(31)
        ^ stamp
            .modified
            .cast_unsigned()
            .wrapping_mul(0xff51_afd7_ed55_8ccd);
    let [low @ .., _, _, _, _] = (mixed ^ (mixed >> 32)).to_le_bytes();
    u32::from_le_bytes(low)
}

pub(crate) fn known(row: &Row, first: usize) -> rusqlite::Result<Known> {
    Ok(Known {
        id: ItemId(row.get(first)?),
        path: path(row.get(first + 1)?),
        stamp: stamp(row, first + 2)?,
    })
}

pub(crate) fn add_file(transaction: &Transaction, library: LibraryId, found: &Found) -> Result<()> {
    transaction
        .prepare_cached(
            "INSERT INTO files (library, path, stem, class, bytes, modified, inode)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT (library, path) DO NOTHING",
        )?
        .execute(params![
            library.0,
            bytes(&found.path),
            stem(&found.path),
            class(&found.path),
            size(&found.stamp),
            found.stamp.modified,
            inode(&found.stamp)
        ])?;
    Ok(())
}

fn add_to_album(transaction: &Transaction, album: AlbumId, items: &[ItemId]) -> Result<()> {
    for item in items {
        transaction
            .prepare_cached(
                "INSERT OR IGNORE INTO album_files (album, file)
                 SELECT ?1, id FROM files WHERE id = ?2",
            )?
            .execute(params![album.0, item.0])?;
    }
    Ok(())
}

pub(crate) fn finish(
    transaction: Transaction,
    groups: &BTreeSet<Group>,
    mut before: HashMap<ItemId, Item>,
) -> Result<Change> {
    for group in groups {
        regroup(&transaction, group)?;
    }
    let mut change = Change::default();
    for (id, item) in visible(&transaction, groups)? {
        if before.remove(&id).as_ref() != Some(&item) {
            change.upserted.push(item);
        }
    }
    change.removed = before.into_keys().collect();
    transaction.commit()?;
    Ok(change)
}

fn regroup(transaction: &Transaction, (library, stem): &Group) -> Result<()> {
    transaction
        .prepare_cached(
            "UPDATE files SET leader = CASE
                WHEN class = 1 OR class = 2 AND inspected = 1 AND milliseconds <= ?3 THEN (
                    SELECT id FROM files AS photo
                    WHERE photo.library = ?1 AND photo.stem = ?2 AND photo.class = 0
                    ORDER BY path LIMIT 1
                )
             END WHERE library = ?1 AND stem = ?2",
        )?
        .execute(params![library, stem, LONGEST_LIVE_PHOTO])?;
    Ok(())
}

fn group_of(transaction: &Transaction, id: ItemId) -> Result<Option<Group>> {
    Ok(transaction
        .prepare_cached("SELECT library, stem FROM files WHERE id = ?1")?
        .query_row([id.0], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?)
}

pub(crate) fn visible(
    transaction: &Transaction,
    groups: &BTreeSet<Group>,
) -> Result<HashMap<ItemId, Item>> {
    let mut query =
        transaction.prepare_cached(&format!("{ITEM} AND library = ?1 AND stem = ?2"))?;
    let mut items = HashMap::new();
    for (library, stem) in groups {
        for item in query.query_map(params![library, stem], item)? {
            let item = item?;
            items.insert(item.id, item);
        }
    }
    Ok(items)
}

fn item(row: &Row) -> rusqlite::Result<Item> {
    let size = match (row.get(3)?, row.get(4)?) {
        (Some(width), Some(height)) => Some(Size { width, height }),
        _ => None,
    };
    let kind = match (row.get(5)?, row.get(8)?) {
        (2, _) => Kind::Video {
            milliseconds: row.get::<_, Option<_>>(6)?.unwrap_or_default(),
        },
        (_, true) => Kind::Live,
        (_, false) => Kind::Photo,
    };
    let thumbnail = match row.get::<_, Option<i64>>(7)? {
        None => Thumbnail::Pending,
        Some(MISSING_CODEC) => Thumbnail::MissingCodec,
        Some(version) => {
            u32::try_from(version).map_or(Thumbnail::Failed, |version| Thumbnail::Ready { version })
        }
    };
    Ok(Item {
        id: ItemId(row.get(0)?),
        library: LibraryId(row.get(1)?),
        taken: LocalTime(row.get(2)?),
        size,
        kind,
        thumbnail,
    })
}

fn stamp(row: &Row, column: usize) -> rusqlite::Result<Stamp> {
    Ok(Stamp {
        bytes: row.get::<_, i64>(column)?.cast_unsigned(),
        modified: row.get(column + 1)?,
        inode: row
            .get::<_, Option<i64>>(column + 2)?
            .map(i64::cast_unsigned),
    })
}

const fn size(stamp: &Stamp) -> i64 {
    stamp.bytes.cast_signed()
}

fn inode(stamp: &Stamp) -> Option<i64> {
    stamp.inode.map(u64::cast_signed)
}

fn class(path: &Path) -> i64 {
    match Class::of(path) {
        Some(Class::Photo) | None => 0,
        Some(Class::Raw) => 1,
        Some(Class::Video) => 2,
    }
}

pub(crate) fn stem(path: &Path) -> Vec<u8> {
    let name = path.file_stem().unwrap_or_default().to_ascii_lowercase();
    bytes(&path.with_file_name(name)).to_vec()
}

fn contents(scope: &Path) -> (Vec<u8>, Vec<u8>) {
    let scope = bytes(scope);
    if scope.is_empty() {
        return (Vec::new(), vec![u8::MAX; LONGEST_NAME + 1]);
    }
    let after_slash = b'/' + 1;
    ([scope, b"/"].concat(), [scope, &[after_slash]].concat())
}

pub(crate) fn bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_bytes()
}

pub(crate) fn path(bytes: Vec<u8>) -> PathBuf {
    OsString::from_vec(bytes).into()
}
