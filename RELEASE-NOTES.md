# Empire Mod Manager 2.0.0

Native Rust rewrite. Extract the ZIP into a writable folder and open `EmpireModManager.exe`.
No .NET runtime or installer is needed.

## Changes in 2.0.0

- Rewritten in Rust with an egui interface; ships as a single executable instead of a .NET runtime folder.
- Reads and writes the same `data` folder files as 1.2.x. Copy your existing `data` folder beside the new executable to keep
  presets, categories, custom listings, Workshop cache and preferences.
- Installed sizes and dates are now computed even when online lookups are disabled.
- Updates are published from the [Empire-Mod-Manager-Rust](https://github.com/Gabriel-Barney/Empire-Mod-Manager-Rust) repository.

## Upgrading from 1.2.x

The .NET 1.2.x versions check the original repository and will not offer this release. Download the 2.0.0 ZIP once,
extract it, and copy your old `data` folder into it. Later updates install automatically.
