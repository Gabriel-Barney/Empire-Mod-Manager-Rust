# Glossary

Terms used in the code, tests and documentation. Each points to where it lives.

| Term | Meaning | In the code |
| --- | --- | --- |
| **Game root** | The parent installation folder that contains `corruption` and/or `GameData`, each with `StarWarsG.exe`. | `Settings::game_root`, `game::valid_root` |
| **Game edition** | The target game: Forces of Corruption (`FoC`, folder `corruption`) or Empire at War (`EaW`, folder `GameData`). The two codes are stored in the JSON files and never change. | `game::GameEdition` |
| **Mod source** | Where a mod was found: `Local` (an edition's `Mods` folder) or `Workshop` (a Steam Workshop content folder, always played with Forces of Corruption). | `game::ModSource` |
| **Mod identity** | The key that decides whether two paths name the same mod: case, `/` versus `\`, trailing separators and `.`/`..` segments are ignored; the disk is never consulted. The original spelling is what is shown and saved. | `util::ModKey` |
| **Catalog entry** | A discovered mod with resolved metadata and its current availability. | `catalog::Catalog::entries` |
| **modinfo** | Metadata supplied with the mod (`modinfo.json`). | `library::scan` |
| **Workshop metadata** | The title and update date Steam reports for a Workshop item, cached in `workshop-names.json`. | `workshop::WorkshopNames` |
| **Mod override** | User-supplied listing metadata (name, version, type) stored in `listings.json`. It wins over Workshop metadata, which wins over modinfo. | `model::ListingOverrides`, `Catalog::set_override` |
| **Availability check** | Verifying on disk that a mod folder still exists. | `Catalog::check_availability`, `Catalog::is_available` |
| **Library category** | A user-defined group for browsing the library; `Uncategorized` is the fallback that cannot be deleted. Explicit order inside a category is saved. | `organization::Organization` |
| **Preset** | A named list of mods for one game edition. | `model::Preset` |
| **Preset entry** | A saved slot in a preset. It survives the mod disappearing from disk and is shown as missing. | `model::Preset::mods` |
| **Load order** | The order of a preset's entries, which is the order of the `MODPATH=` / `STEAMMOD=` launch arguments. | `launcher::build` |
| **Workspace** | The loaded presets and folders, the selected preset and whether there are unsaved changes. | `workspace::Workspace` |
| **Projection** | The rows the library table shows for the current search, sort and collapsed categories, rebuilt only when an input changes. | `projection::project`, `projection::RowCache` |
| **Storage location** | The folder holding `data` and the reports: the executable's folder, or `EMPIRE_MOD_MANAGER_HOME`. | `storage::Storage` |
