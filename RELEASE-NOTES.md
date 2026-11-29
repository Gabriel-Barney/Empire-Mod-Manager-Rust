# Empire Mod Manager 2.0.1

Reliability and performance update. Extract the ZIP into a writable folder and open `EmpireModManager.exe`, or let
2.0.0 install it automatically. Your `data` folder is kept and its files are unchanged in format.

## Changes in 2.0.1

- Safer saves: every settings file is written to its own temporary file, flushed to disk and only then swapped in, with
  the previous version kept as `.bak`. A failed save never damages the file or its backup, and two copies of the program
  saving at once can no longer corrupt a file.
- The Workshop name cache keeps titles looked up by other copies of the program instead of overwriting them.
- The library table stays fast with large libraries: rows are rebuilt only when the search, sorting, categories or
  mods change.
- Custom listings now take priority over Steam Workshop titles in the library and in existing presets.
- Dropping a mod next to one that was never sorted into place keeps that order after a restart.
- The same mod folder is recognised however its path is written (case, `/` or `\`, trailing separators), so it can no
  longer be added to a preset twice.
- File sizes that could only be partly read are shown as a minimum (`≥`).
- The launch preview's copy button now copies a ready-to-paste PowerShell command.
- Updates retry briefly when Windows or a virus scanner has a file locked, and keep the backup if restoring it fails.

## Upgrading from 1.2.x

The .NET 1.2.x versions check the original repository and will not offer this release. Download the ZIP once,
extract it, and copy your old `data` folder into it. Later updates install automatically.
