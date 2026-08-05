Shiyong portable distribution
=============================

Start the application with Shiyong.exe.

The portable.marker file keeps all writable state inside data/ beside the
application. The directory is created on first launch with these categories:

  data/                SQLite database and its WAL files
  data/config/         writable user configuration files
  data/cache/          rebuildable application and source-icon caches
  data/logs/           bounded diagnostic logs (never note content)
  data/backups/        reserved for local database backups
  data/temp/           disposable runtime files

Program files are grouped separately:

  bin/                 optional helper executables
  conf/                versioned non-secret defaults and release manifest
  lib/                 dynamically loaded runtime and feature libraries
  resources/           icons, legal notices, and static product resources

Keep the whole directory together when moving the portable installation.
Windows 10/11 normally includes the required Microsoft Edge WebView2 Runtime.
If WebView2 is missing, install the Evergreen Runtime from Microsoft or use the
MSI distribution, which downloads it during installation.

The Rust runtime includes its required private MSVC runtime statically. No
separate Visual C++ Redistributable installation is required.
