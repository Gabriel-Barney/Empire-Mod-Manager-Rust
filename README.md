# Empire Mod Manager (Rust)

**Organize your mods. Save your setups. Launch your next campaign.**

A native Rust port of [Empire Mod Manager](https://github.com/Gabriel-Barney/Empire-Mod-Manager), the portable
mod and preset manager for **Star Wars: Empire at War Gold Pack** (Empire at War and Forces of Corruption).
The release is a single `EmpireModManager.exe` with no runtime to install.

**Download:** get `EmpireModManager-<version>-win-x64.zip` from the [releases page](https://github.com/Gabriel-Barney/Empire-Mod-Manager-Rust/releases), extract it to a writable folder and run `EmpireModManager.exe`.

## Features

Everything from the .NET 1.2.4 version:

- **Mod discovery** of local (`corruption\Mods`, `GameData\Mods`) and Steam Workshop (`workshop\content\32470`) mods, with
  Steam registry / `libraryfolders.vdf` / `SteamLibrary` auto-detection and a Folders dialog.
- **Presets**: create, duplicate, rename, delete and save ordered mod combinations for either edition. New additions go
  above existing entries. Unsaved changes are offered for saving on close.
- **Launch**: preview/copy the command, launch with `MODPATH=` / `STEAMMOD=` arguments passed individually, or start the
  unmodded game with an empty preset. Missing, duplicate or wrong-edition mods block launch with an explanation.
- **Library organization**: categories (create, rename, delete, collapse), drag-and-drop mods between/within categories,
  drag categories to reorder, multi-select with Ctrl/Shift, right-click menus.
- **Columns**: sort by any column (values sort numerically, unknowns last), drag headings to reorder, drag dividers to
  resize, double-click a divider to fit, show/hide columns; saved in `data/columns.json`.
- **Custom listings**: edit display name, version and mod type without touching mod files.
- **Workshop details**: titles and update dates from Steam's public API, cached for offline use.
- **File details**: installed size and newest file date, computed in the background.
- **Window preferences**: size, position and maximized state restored within the available monitor.
- **Self-updater**: checks GitHub releases, verifies SHA-256 (checksum file and/or GitHub digest) and the package
  manifest, replaces files with rollback on failure, keeps `data/`, and restarts.

## Data compatibility

Settings live in a `data` folder beside the executable and use the **same JSON files and format** as the .NET version
(`presets.json`, `listings.json`, `organization.json`, `workshop-names.json`, `columns.json`, `window.json`,
`updates.json`). To migrate, copy the old installation's `data` folder next to the new `EmpireModManager.exe`.

## Building

Requires Rust (stable, MSVC target) and the Visual Studio C++ build tools.

```powershell
cargo test
cargo build --release
```

`./package-release.ps1` builds, tests and packages `releases/EmpireModManager-<version>-win-x64.zip` with its
`update-manifest.json` and `.sha256` checksum, then runs `--self-test` and `--smoke-test` on the extracted copy.
It uses the project-local toolchain in `.tools/` when present.

### Command-line checks

| Flag | Purpose |
| --- | --- |
| `--self-test` | Scanning, metadata, presets/backups, launch arguments, listings and organization on temporary fixtures. Writes `self-test-results.txt`; exit code 0 on success. |
| `--smoke-test` | Renders the main window and dialogs to `*-preview.png` and exits. Never writes window placement. |
| `--scan` | Writes `scan-report.json` using auto-detected folders. |
| `--refresh-workshop` | Looks up Workshop titles for the configured folders and writes `workshop-lookup-report.json`. |

Set `EMPIRE_MOD_MANAGER_HOME` to use a different folder than the executable's for `data` and reports (useful for testing).

## Publishing updates

Bump `version` in `Cargo.toml`, update `RELEASE-NOTES.md`, and push a matching tag (`v2.0.1`). The `Publish Windows release`
workflow builds, tests and uploads the ZIP and checksum. The updater accepts only assets from this repository whose
checksum, manifest and executable version all match.

## Code layout

| File | Contents |
| --- | --- |
| `src/game.rs` | Game editions, folder layout, executable name, Steam discovery |
| `src/storage.rs` | Storage location, hardened JSON saves, cross-process file locks |
| `src/model.rs` | Mods, presets, settings, preset files, custom listings |
| `src/library.rs` | Mod scanning, file sizes/dates |
| `src/catalog.rs` | Discovered mods with resolved metadata and availability |
| `src/projection.rs` | Library rows: search, categories, column sorting with natural version order |
| `src/organization.rs` | Library categories and their order |
| `src/workspace.rs` | Presets being edited, unsaved changes, launch |
| `src/launcher.rs` | Launch command building and process start |
| `src/workshop.rs` | Steam Workshop name/date lookup and cache |
| `src/prefs.rs` | Column, window and update preferences |
| `src/updater.rs` | GitHub release check, download, verification, install and rollback |
| `src/platform.rs` | Windows API wrappers (registry, drives, processes, shell, version resources, DWM) |
| `src/selftest.rs` | `--self-test` |
| `src/ui/` | egui interface: theme, panels, library table, dialogs, update flow |

See [CONTRIBUTING.md](CONTRIBUTING.md) for the checks and compatibility rules and [docs/glossary.md](docs/glossary.md)
for terms.

## License

[MIT](LICENSE)
