# ADR 0001: Keep the .NET JSON files and harden how they are written

Status: accepted (2026-11-29)

## Context

The portable `data` folder is shared with the earlier .NET release: users migrate by copying it, and both
releases read the same seven files (`presets.json`, `listings.json`, `organization.json`, `workshop-names.json`,
`columns.json`, `window.json`, `updates.json`) with PascalCase fields, `FoC`/`EaW` codes and verbatim path
strings. The previous Rust writer replaced the primary file by rename, but:

- every save used the same `<file>.tmp` name, so two writers could interleave;
- the backup was produced by copying straight onto `<file>.bak`, so a failed copy could leave a torn backup;
- nothing was flushed to disk before the rename;
- two copies of the program (or the GUI and `--refresh-workshop`) could overwrite each other's Workshop cache.

## Decision

Keep the file names, fields and value spellings exactly as they are; no schema version and no migration step.
Change only how files are written, in `src/storage.rs`:

1. Serialise first; nothing touches the disk if serialisation fails.
2. Take `<file>.lock`, opened with no sharing and delete-on-close, so saves of one file are serialised across
   threads and processes. Waiting is bounded (about ten seconds) and reported as "being saved by another process".
3. Write and `sync_all` a unique temporary file `.<file>.<pid>-<n>.tmp` in the same folder.
4. If the primary exists, copy it to a separate `.<file>.<pid>-<n>.bak.tmp`, flush it, then rename it over
   `<file>.bak`. A backup failure aborts the save with the primary untouched.
5. Rename the temporary file over the primary.
6. Remove any temporary file that was not published, whatever happened.

Only Windows sharing and lock errors (`ERROR_SHARING_VIOLATION`, `ERROR_LOCK_VIOLATION`, `ERROR_ACCESS_DENIED`)
are retried, for about a second per step; every other error is returned to the caller and shown to the user.
The updater uses the same `storage::transient` rule.

Whole-file saves are last-writer-wins: the lock prevents torn files, not lost updates. Where keeping another
writer's changes matters (the Workshop cache, which the GUI and the CLI both refresh), `storage::update_json`
holds the lock across read, merge and write; the Workshop merge keeps whichever entry was checked last.

The storage location is chosen once at startup (`Storage::from_environment`: the executable's folder or
`EMPIRE_MOD_MANAGER_HOME`) and passed to every load and save. Reading `presets.json` no longer runs Steam
discovery as a serde default; `model::parse_state` takes the detection as an explicit argument, used only when
the file has no settings.

## Alternatives considered

- **New versioned format with a migration.** Cleaner long-term, but breaks the copy-the-folder migration and
  downgrades to the .NET release, and adds a migration path to test. Rejected while both releases are in use.
- **A database (SQLite).** Solves concurrency, but adds a dependency, loses human-readable files users edit and
  restore by hand, and breaks compatibility. Rejected.
- **Per-field merge for every file.** Would avoid lost updates for presets and categories too, but these are
  edited from one window at a time and their merge rules (order, deletions) are ambiguous. Deferred until a
  real concurrent writer exists.

## Consequences

- Old data opens and saves unchanged; `.bak` always holds the previous complete save.
- A crash leaves at most a hidden `.<file>.*.tmp`, which is never read and is ignored by later saves.
- A second program saving the same preset file still replaces it; the Workshop cache is the only merged file.
