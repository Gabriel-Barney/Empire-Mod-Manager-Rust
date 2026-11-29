# Contributing

## Checks

Run these from a Windows MSVC shell before sending a change. When Cargo is not on `PATH`, use the project-local
toolchain in `.tools/` (`package-release.ps1` selects it automatically); cached dependencies can add `--offline`.

```powershell
cargo fmt --check
cargo clippy --locked --release --all-targets -- -D warnings
cargo test --locked --release
./package-release.ps1
```

`package-release.ps1` builds, tests and packages the release ZIP, then runs `--self-test` and `--smoke-test` on the
extracted copy. On a machine without OpenGL (some CI runners and remote sessions) use
`./package-release.ps1 -SkipSmokeTest`; the smoke test then has to be run on a machine with a GPU.

Two tests are ignored by default:

- `updater::package_tests` installs a real release ZIP: set `EMM_TEST_ZIP` to its path and run
  `cargo test --release -- --ignored package`.
- `projection::tests::projection_timing` prints library projection timings for 1,500 mods:
  `cargo test --release -- --ignored projection_timing --nocapture`.

## Compatibility rules

- The JSON files in `data/`, their field names, the `FoC`/`EaW` codes and saved path spellings are shared with the
  .NET release. Do not rename or reinterpret them; see [ADR 0001](docs/adr/0001-storage-compatibility.md).
- Save JSON only through `storage::write_json` (or `storage::update_json` when another writer's changes must be kept).
- Game folders, executable names and the Steam app ID live in `src/game.rs`; compare mod paths with `util::ModKey`.
- Keep CLI flags, report file names, launch argument order and auto-save before launch unchanged.

Terms are defined in the [glossary](docs/glossary.md).
