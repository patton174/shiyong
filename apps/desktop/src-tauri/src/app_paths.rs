use std::{
    fs, io,
    path::{Path, PathBuf},
};

const PORTABLE_MARKER: &str = "portable.marker";
const DATABASE_FILE: &str = "shiyong.db";
const ICON_CACHE_FILE: &str = "source-icons.json";
const LOG_FILE: &str = "shiyong.log";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StorageMode {
    Installed,
    Portable,
    VisualQa,
}

impl StorageMode {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Installed => "installed",
            Self::Portable => "portable",
            Self::VisualQa => "visual-qa",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct AppPaths {
    mode: StorageMode,
    database_path: PathBuf,
    config_dir: PathBuf,
    cache_dir: PathBuf,
    log_dir: PathBuf,
    temp_dir: PathBuf,
    backup_dir: PathBuf,
    legacy_data_dir: Option<PathBuf>,
}

impl AppPaths {
    pub(crate) fn installed(
        config_root: PathBuf,
        local_data_root: PathBuf,
        cache_root: PathBuf,
        log_root: PathBuf,
        legacy_data_dir: PathBuf,
    ) -> Self {
        Self {
            mode: StorageMode::Installed,
            database_path: local_data_root.join("data").join(DATABASE_FILE),
            config_dir: config_root.join("config"),
            cache_dir: cache_root.join("cache"),
            log_dir: log_root,
            temp_dir: local_data_root.join("temp"),
            backup_dir: local_data_root.join("backups"),
            legacy_data_dir: Some(legacy_data_dir),
        }
    }

    pub(crate) fn portable(executable_dir: &Path) -> Self {
        let data_root = executable_dir.join("data");
        Self {
            mode: StorageMode::Portable,
            database_path: data_root.join(DATABASE_FILE),
            config_dir: data_root.join("config"),
            cache_dir: data_root.join("cache"),
            log_dir: data_root.join("logs"),
            temp_dir: data_root.join("temp"),
            backup_dir: data_root.join("backups"),
            legacy_data_dir: Some(executable_dir.join("user-data")),
        }
    }

    pub(crate) fn visual_qa(root: &Path) -> Self {
        Self {
            mode: StorageMode::VisualQa,
            database_path: root.join(DATABASE_FILE),
            config_dir: root.join("config"),
            cache_dir: root.join("cache"),
            log_dir: root.join("logs"),
            temp_dir: root.join("temp"),
            backup_dir: root.join("backups"),
            legacy_data_dir: None,
        }
    }

    pub(crate) fn portable_root(executable_path: &Path) -> Option<PathBuf> {
        let executable_dir = executable_path.parent()?;
        executable_dir
            .join(PORTABLE_MARKER)
            .is_file()
            .then(|| executable_dir.to_path_buf())
    }

    pub(crate) fn prepare(&self) -> io::Result<()> {
        for directory in [
            self.database_path.parent(),
            Some(self.config_dir.as_path()),
            Some(self.cache_dir.as_path()),
            Some(self.log_dir.as_path()),
            Some(self.temp_dir.as_path()),
            Some(self.backup_dir.as_path()),
        ]
        .into_iter()
        .flatten()
        {
            fs::create_dir_all(directory)?;
        }

        if let Some(legacy_data_dir) = &self.legacy_data_dir {
            self.migrate_legacy_files(legacy_data_dir)?;
        }
        Ok(())
    }

    pub(crate) fn database_path(&self) -> &Path {
        &self.database_path
    }

    pub(crate) fn data_dir(&self) -> &Path {
        self.database_path.parent().unwrap_or(&self.database_path)
    }

    pub(crate) fn asset_object_root(&self) -> &Path {
        self.data_dir()
    }

    pub(crate) fn asset_import_temp_dir(&self) -> PathBuf {
        self.temp_dir.join("import")
    }

    pub(crate) fn asset_path(&self, relative_path: &str) -> Option<PathBuf> {
        let relative = Path::new(relative_path);
        if relative.is_absolute()
            || relative
                .components()
                .any(|component| !matches!(component, std::path::Component::Normal(_)))
        {
            return None;
        }
        Some(self.data_dir().join(relative))
    }

    pub(crate) fn asset_open_path(
        &self,
        asset_id: &str,
        open_id: &str,
        original_name: &str,
    ) -> Option<PathBuf> {
        let name = Path::new(original_name);
        if name.is_absolute()
            || name.components().count() != 1
            || !matches!(
                name.components().next(),
                Some(std::path::Component::Normal(_))
            )
        {
            return None;
        }
        Some(
            self.temp_dir
                .join("open")
                .join(asset_id)
                .join(open_id)
                .join(name),
        )
    }

    pub(crate) fn reset_asset_open_cache(&self) -> io::Result<()> {
        let open_cache = self.temp_dir.join("open");
        if open_cache.exists() {
            fs::remove_dir_all(&open_cache)?;
        }
        fs::create_dir_all(open_cache)
    }

    pub(crate) fn log_dir(&self) -> &Path {
        &self.log_dir
    }

    pub(crate) fn icon_cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    pub(crate) fn log_file(&self) -> PathBuf {
        self.log_dir.join(LOG_FILE)
    }

    pub(crate) const fn storage_mode(&self) -> StorageMode {
        self.mode
    }

    pub(crate) fn mark_release_smoke_frontend_ready(&self) -> io::Result<bool> {
        if self.mode != StorageMode::VisualQa
            || std::env::var("SHIYONG_RELEASE_SMOKE").as_deref() != Ok("1")
        {
            return Ok(false);
        }
        let root = self
            .database_path
            .parent()
            .ok_or_else(|| io::Error::other("visual QA database path has no parent"))?;
        fs::write(root.join("frontend-ready.marker"), b"ready\n")?;
        Ok(true)
    }

    fn migrate_legacy_files(&self, legacy_data_dir: &Path) -> io::Result<()> {
        self.migrate_database(legacy_data_dir)?;
        migrate_file_if_absent(
            &legacy_data_dir.join(ICON_CACHE_FILE),
            &self.cache_dir.join(ICON_CACHE_FILE),
        )?;
        migrate_file_if_absent(
            &legacy_data_dir.join("cache").join(ICON_CACHE_FILE),
            &self.cache_dir.join(ICON_CACHE_FILE),
        )?;
        migrate_legacy_logs(&legacy_data_dir.join("logs"), &self.log_dir)
    }

    fn migrate_database(&self, legacy_data_dir: &Path) -> io::Result<()> {
        if self.database_path.exists() {
            return Ok(());
        }

        let source_root = [legacy_data_dir.to_path_buf(), legacy_data_dir.join("data")]
            .into_iter()
            .find(|candidate| candidate.join(DATABASE_FILE).is_file());
        let Some(source_root) = source_root else {
            return Ok(());
        };

        let destination_dir = self
            .database_path
            .parent()
            .ok_or_else(|| io::Error::other("database path has no parent directory"))?;
        fs::create_dir_all(destination_dir)?;

        // Publish the main database last. Its presence is the migration commit
        // marker, so an interrupted auxiliary-file move remains retryable.
        let files = ["shiyong.db-wal", "shiyong.db-shm", DATABASE_FILE]
            .into_iter()
            .filter_map(|name| {
                let source = source_root.join(name);
                source
                    .is_file()
                    .then(|| (source, destination_dir.join(name)))
            })
            .collect::<Vec<_>>();
        let mut staged = Vec::with_capacity(files.len());

        for (source, destination) in &files {
            let temporary = migration_path(destination);
            if temporary.exists() {
                fs::remove_file(&temporary)?;
            }
            if let Err(error) = fs::copy(source, &temporary) {
                for path in &staged {
                    let _ = fs::remove_file(path);
                }
                return Err(error);
            }
            staged.push(temporary);
        }

        let mut published = Vec::with_capacity(files.len());
        for ((_, destination), temporary) in files.iter().zip(&staged) {
            if destination.exists() {
                fs::remove_file(destination)?;
            }
            if let Err(error) = fs::rename(temporary, destination) {
                for path in published.iter().chain(staged.iter()) {
                    let _ = fs::remove_file(path);
                }
                return Err(error);
            }
            published.push(destination.clone());
        }

        if let Err(error) = validate_sqlite_database(&self.database_path) {
            for path in &published {
                let _ = fs::remove_file(path);
            }
            return Err(error);
        }
        for (source, _) in files {
            let _ = fs::remove_file(source);
        }
        Ok(())
    }
}

fn validate_sqlite_database(path: &Path) -> io::Result<()> {
    let connection = rusqlite::Connection::open(path)
        .map_err(|error| io::Error::other(format!("cannot open migrated database: {error}")))?;
    let result = connection
        .query_row("PRAGMA quick_check", [], |row| row.get::<_, String>(0))
        .map_err(|error| io::Error::other(format!("cannot validate migrated database: {error}")))?;
    if result != "ok" {
        return Err(io::Error::other(format!(
            "migrated database integrity check failed: {result}"
        )));
    }
    Ok(())
}

fn migrate_file_if_absent(source: &Path, destination: &Path) -> io::Result<()> {
    if !source.is_file() || destination.exists() || source == destination {
        return Ok(());
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = migration_path(destination);
    if temporary.exists() {
        fs::remove_file(&temporary)?;
    }
    fs::copy(source, &temporary)?;
    fs::rename(temporary, destination)?;
    let _ = fs::remove_file(source);
    Ok(())
}

fn migration_path(destination: &Path) -> PathBuf {
    let file_name = destination
        .file_name()
        .map_or_else(|| "file".into(), |name| name.to_string_lossy());
    destination.with_file_name(format!("{file_name}.migration.tmp"))
}

fn migrate_legacy_logs(source_dir: &Path, destination_dir: &Path) -> io::Result<()> {
    let Ok(entries) = fs::read_dir(source_dir) else {
        return Ok(());
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let name_text = name.to_string_lossy();
        if entry.file_type()?.is_file() && name_text.starts_with(LOG_FILE) {
            migrate_file_if_absent(&entry.path(), &destination_dir.join(name))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temporary_root(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time should be available")
            .as_nanos();
        std::env::temp_dir().join(format!("shiyong-{name}-{}-{nonce}", std::process::id()))
    }

    #[test]
    fn portable_layout_stays_beside_the_distribution() {
        let root = temporary_root("portable-layout");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join(PORTABLE_MARKER), b"Shiyong portable mode\n").unwrap();

        assert_eq!(
            AppPaths::portable_root(&root.join("Shiyong.exe")),
            Some(root.clone())
        );
        let paths = AppPaths::portable(&root);
        paths.prepare().unwrap();
        assert_eq!(paths.database_path(), root.join("data").join(DATABASE_FILE));
        assert_eq!(paths.storage_mode(), StorageMode::Portable);
        assert!(root.join("data").join("config").is_dir());
        assert!(root.join("data").join("logs").is_dir());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn portable_layout_migrates_the_previous_user_data_tree() {
        let root = temporary_root("portable-user-data-migration");
        let legacy = root.join("user-data");
        fs::create_dir_all(legacy.join("data")).unwrap();
        fs::create_dir_all(legacy.join("cache")).unwrap();
        fs::create_dir_all(legacy.join("logs")).unwrap();
        let connection = Connection::open(legacy.join("data").join(DATABASE_FILE)).unwrap();
        connection
            .execute_batch("CREATE TABLE portable_probe(value TEXT NOT NULL); INSERT INTO portable_probe VALUES ('preserved');")
            .unwrap();
        drop(connection);
        fs::write(legacy.join("cache").join(ICON_CACHE_FILE), b"icons").unwrap();
        fs::write(legacy.join("logs").join(LOG_FILE), b"log").unwrap();

        let paths = AppPaths::portable(&root);
        paths.prepare().unwrap();

        let migrated = Connection::open(paths.database_path()).unwrap();
        let value: String = migrated
            .query_row("SELECT value FROM portable_probe", [], |row| row.get(0))
            .unwrap();
        assert_eq!(value, "preserved");
        assert_eq!(
            fs::read(paths.icon_cache_dir().join(ICON_CACHE_FILE)).unwrap(),
            b"icons"
        );
        assert_eq!(fs::read(paths.log_file()).unwrap(), b"log");
        assert!(!legacy.join("data").join(DATABASE_FILE).exists());
        drop(migrated);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn installed_layout_migrates_legacy_database_cache_and_logs() {
        let root = temporary_root("installed-migration");
        let live = root.join("live");
        let legacy = root.join("roaming");
        fs::create_dir_all(&live).unwrap();
        fs::create_dir_all(legacy.join("logs")).unwrap();
        let live_database = live.join(DATABASE_FILE);
        let connection = Connection::open(&live_database).unwrap();
        connection
            .pragma_update(None, "journal_mode", "WAL")
            .unwrap();
        connection
            .pragma_update(None, "wal_autocheckpoint", 0)
            .unwrap();
        connection
            .execute_batch(
                "CREATE TABLE migration_probe(value TEXT NOT NULL);
                 INSERT INTO migration_probe(value) VALUES ('preserved from WAL');",
            )
            .unwrap();
        assert!(live.join("shiyong.db-wal").is_file());
        for name in [DATABASE_FILE, "shiyong.db-wal", "shiyong.db-shm"] {
            fs::copy(live.join(name), legacy.join(name)).unwrap();
        }
        drop(connection);
        fs::write(legacy.join(ICON_CACHE_FILE), b"icons").unwrap();
        fs::write(legacy.join("logs").join(LOG_FILE), b"log").unwrap();

        let paths = AppPaths::installed(
            root.join("config-root"),
            root.join("local-root"),
            root.join("cache-root"),
            root.join("log-root"),
            legacy.clone(),
        );
        paths.prepare().unwrap();

        let migrated = Connection::open(paths.database_path()).unwrap();
        let value: String = migrated
            .query_row("SELECT value FROM migration_probe", [], |row| row.get(0))
            .unwrap();
        assert_eq!(value, "preserved from WAL");
        drop(migrated);
        assert_eq!(
            fs::read(paths.icon_cache_dir().join(ICON_CACHE_FILE)).unwrap(),
            b"icons"
        );
        assert_eq!(fs::read(paths.log_file()).unwrap(), b"log");
        assert!(!legacy.join(DATABASE_FILE).exists());
        assert!(!legacy.join(ICON_CACHE_FILE).exists());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn invalid_legacy_database_is_not_committed_or_deleted() {
        let root = temporary_root("invalid-migration");
        let legacy = root.join("legacy");
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join(DATABASE_FILE), b"not a sqlite database").unwrap();

        let paths = AppPaths::installed(
            root.join("config"),
            root.join("local"),
            root.join("cache"),
            root.join("logs"),
            legacy.clone(),
        );
        let error = paths.prepare().unwrap_err();

        assert!(error.to_string().contains("migrated database"));
        assert_eq!(
            fs::read(legacy.join(DATABASE_FILE)).unwrap(),
            b"not a sqlite database"
        );
        assert!(!paths.database_path().exists());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn existing_database_wins_over_legacy_data() {
        let root = temporary_root("migration-conflict");
        let legacy = root.join("legacy");
        let local = root.join("local");
        fs::create_dir_all(&legacy).unwrap();
        fs::create_dir_all(local.join("data")).unwrap();
        fs::write(legacy.join(DATABASE_FILE), b"old").unwrap();
        fs::write(local.join("data").join(DATABASE_FILE), b"new").unwrap();

        let paths = AppPaths::installed(
            root.join("config"),
            local,
            root.join("cache"),
            root.join("logs"),
            legacy.clone(),
        );
        paths.prepare().unwrap();

        assert_eq!(fs::read(paths.database_path()).unwrap(), b"new");
        assert_eq!(fs::read(legacy.join(DATABASE_FILE)).unwrap(), b"old");

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn asset_paths_cannot_escape_managed_directories() {
        let root = temporary_root("asset-path-safety");
        fs::create_dir_all(&root).unwrap();
        let paths = AppPaths::visual_qa(&root);

        assert_eq!(
            paths.asset_path("objects/sha256/ab/abcdef"),
            Some(root.join("objects/sha256/ab/abcdef"))
        );
        assert!(paths.asset_path("../outside").is_none());
        assert!(paths.asset_path("objects/../outside").is_none());
        assert!(
            paths
                .asset_open_path("asset-id", "open-id", "report.pdf")
                .is_some()
        );
        assert!(
            paths
                .asset_open_path("asset-id", "open-id", "../report.pdf")
                .is_none()
        );
        paths.reset_asset_open_cache().unwrap();
        assert!(root.join("temp/open").is_dir());

        fs::remove_dir_all(root).unwrap();
    }
}
