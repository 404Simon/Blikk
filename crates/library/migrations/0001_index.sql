CREATE TABLE libraries (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    volume TEXT,
    folder BLOB NOT NULL
) STRICT;

CREATE TABLE ignored_drives (
    volume TEXT PRIMARY KEY
) STRICT, WITHOUT ROWID;

CREATE TABLE files (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    library INTEGER NOT NULL REFERENCES libraries ON DELETE CASCADE,
    path BLOB NOT NULL,
    stem BLOB NOT NULL,
    class INTEGER NOT NULL,
    bytes INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    inode INTEGER,
    leader INTEGER,
    inspected INTEGER NOT NULL DEFAULT 0,
    taken INTEGER NOT NULL DEFAULT 0,
    width INTEGER,
    height INTEGER,
    milliseconds INTEGER,
    motion INTEGER,
    thumbnail INTEGER,
    UNIQUE (library, path)
) STRICT;

CREATE INDEX files_by_stem ON files (library, stem);
CREATE INDEX files_to_inspect ON files (library, modified DESC) WHERE inspected = 0;
CREATE INDEX files_to_draw ON files (library, taken DESC) WHERE inspected = 1 AND thumbnail IS NULL;
CREATE INDEX files_by_leader ON files (leader) WHERE leader IS NOT NULL;

CREATE TABLE albums (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL
) STRICT;

CREATE TABLE album_files (
    album INTEGER NOT NULL REFERENCES albums ON DELETE CASCADE,
    file INTEGER NOT NULL REFERENCES files ON DELETE CASCADE,
    PRIMARY KEY (album, file)
) STRICT, WITHOUT ROWID;

CREATE INDEX album_files_by_file ON album_files (file);
