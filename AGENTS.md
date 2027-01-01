# Blikk

A photo and video viewer for Linux desktops. A service indexes libraries, the app only shows them.

## Layout

- `crates/core`: types, the socket protocol and its client, and the paths on disk.
- `crates/library`: scans folders and keeps the index in SQLite.
- `crates/media`: reads dates and sizes and draws thumbnails of photos, RAW files and videos.
- `crates/daemon`: the `blikk` service. It follows libraries, runs the workers that read files, and answers the app.
- `crates/gui`: the `blikk-desktop` app. It shows what the service knows, drawn with Rune.

## Rules

- Files in a library are append only. Only the import may create files there, and nothing may change or remove one.
- The index and the thumbnails live on the computer, never on a drive.
- The app never reads the index or scans a folder.
- Until 1.0.0, a schema change edits the one migration in `crates/library/migrations`. From 1.0.0 on, it is a new file, and released ones never change.

## Checks

Run `just check` before every commit. CI runs the same commands.
