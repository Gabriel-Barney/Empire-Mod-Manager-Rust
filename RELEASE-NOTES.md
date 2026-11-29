# Empire Mod Manager 2.0.2

Performance update. Extract the ZIP into a writable folder and open `EmpireModManager.exe`, or let 2.0.0 or later
install it automatically. Your `data` folder is kept and its files are unchanged in format.

## Changes in 2.0.2

- Much less CPU after launch: installed sizes and file dates are now read from the folder listing instead of opening
  every file. On a library of about 165,000 files, the work after startup drops from about 5 seconds of a full CPU
  core to under half a second, and the Size and Last updated columns fill in almost immediately. The values shown are
  unchanged.

## Upgrading from 1.2.x

The .NET 1.2.x versions check the original repository and will not offer this release. Download the ZIP once,
extract it, and copy your old `data` folder into it. Later updates install automatically.
