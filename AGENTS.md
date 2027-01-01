# Blikk

A photo and video viewer for Linux desktops. A service indexes libraries, the app only shows them.

## Layout

- `crates/core`: types, the socket protocol and its client, and the paths on disk.

## Rules

- Files in a library are append only. Only the import may create files there, and nothing may change or remove one.
- The index and the thumbnails live on the computer, never on a drive.
- The app never reads the index or scans a folder.

## Checks

Run `just check` before every commit. CI runs the same commands.
