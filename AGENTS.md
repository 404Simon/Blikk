# Blikk

A photo and video viewer for Linux desktops. A service indexes libraries, the app only shows them.

## Layout

- `crates/core`: types, the socket protocol and its client, and the paths on disk.
- `crates/library`: scans folders and keeps the index in SQLite.
- `crates/import`: copies photos from phones, cards and drives into a library, in a process of its own.
- `crates/media`: reads dates and sizes and draws thumbnails of photos, RAW files and videos.
- `crates/daemon`: the `blikk` service. It follows libraries, runs the workers that read files, and answers the app.
- `crates/gui`: the `blikk-desktop` app. It shows what the service knows, drawn with Rune.
- `crates/log`: writes what happens to `service.log` and `app.log` in `~/.local/state/blikk`.

## Rules

- Files in a library are append only. Only the import may create files there, and nothing may change or remove one.
- The index and the thumbnails live on the computer, never on a drive.
- The app never reads the index or scans a folder.
- Everything a user reads is a key in `crates/gui/locales/app`, in every language. Logs are English.
- A log line tells about a change or a failure, never about a single photo that went well. It names no serial numbers.
- Until 1.0.0, a schema change edits the one migration in `crates/library/migrations`. From 1.0.0 on, it is a new file, and released ones never change.

## Performance

- `just dev` runs the app and the service on their own data in `target/dev-home`. It logs how long the service needs for each step, and Rune warns about slow frames and about redrawing at rest.
- While it runs, `scripts/watch-usage` stays silent until a process uses too much memory or the service is busy without work. Every line it prints is a bug.
- `just profile blikk daemon` and `just profile blikk-desktop` record a release build with samply.
- Tests in `budget.rs` fail when the idle service uses processor time or too much memory.

## Checks

Run `just check` before every commit. CI runs the same commands, and also `just test-windows-drive`, `just commits` and `just migrations`. Run `just test-windows-drive` after a change to scanning or importing, it asks for the sudo password.

`just test-phone` runs a whole import from a real phone with the release build and says when to connect, unlock and unplug it. It only reads from the phone, and the copies are deleted afterwards. The same session runs with emulated phones in every test run.
