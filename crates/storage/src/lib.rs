use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::Duration,
};

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use sha2::{Digest, Sha256};
use shiyong_domain::{
    AiPlanningResult, AiSettings, AiStatus, Asset, AssetKind, CheckpointNoteInput, ContentDocument,
    CreateAssetNoteInput, CreateNoteInput, DomainError, GeneralSettings, KnowledgePlan,
    KnowledgeReplanResult, MAX_STRUCTURED_RECORDS_PER_NOTE, Note, NotePlacement, NoteSource,
    NoteSummary, StructuredKnowledgeRecord, UpdateNoteInput, UpdateNoteWithAssetsInput,
    validate_ai_failure_identifiers,
};
use thiserror::Error;
use uuid::Uuid;

const DEFAULT_LIMIT: usize = 100;
const SCHEMA_VERSION: i64 = 8;
const MAX_ASSET_BYTES: u64 = 250 * 1024 * 1024;
const MAX_ASSET_NAME_CHARS: usize = 512;
const AI_SETTINGS_KEY: &str = "ai_settings";
const GENERAL_SETTINGS_KEY: &str = "general_settings";
const AI_SECRET_KEY: &str = "ai_secret";
const EMBEDDING_SECRET_KEY: &str = "embedding_secret";
const DEFAULT_PLAN_KEY: &str = "default";
const MAX_EMBEDDING_DIMENSIONS: usize = 65_536;
const MAX_FRAGMENT_ID_CHARS: usize = 200;
const MAX_FRAGMENT_TEXT_CHARS: usize = 100_000;
const MAX_EMBEDDING_MODEL_CHARS: usize = 200;

#[derive(Debug, Clone, PartialEq)]
pub struct EmbeddingFragment {
    pub fragment_id: String,
    pub text: String,
    pub vector: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SemanticMatch {
    pub note_id: Uuid,
    pub fragment_id: String,
    pub text: String,
    pub cosine_distance: f32,
}

pub struct NoteStore {
    connection: Mutex<Connection>,
}

impl NoteStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        register_sqlite_vec()?;
        let connection = Connection::open(path)?;
        Self::from_connection(connection)
    }

    pub fn in_memory() -> Result<Self, StoreError> {
        register_sqlite_vec()?;
        Self::from_connection(Connection::open_in_memory()?)
    }

    fn from_connection(mut connection: Connection) -> Result<Self, StoreError> {
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        migrate(&mut connection)?;
        verify_sqlite_vec(&connection)?;
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    pub fn create(&self, input: CreateNoteInput) -> Result<Note, StoreError> {
        let content_user_edited = input.content_text.is_some() || input.content_document.is_some();
        let note = input.into_note()?;
        let mut connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let transaction = connection.transaction()?;
        insert_note_row(&transaction, &note, content_user_edited)?;
        transaction.commit()?;

        Ok(note)
    }

    pub fn create_with_assets(
        &self,
        input: CreateNoteInput,
        asset_ids: &[Uuid],
    ) -> Result<Note, StoreError> {
        let content_user_edited = input.content_text.is_some() || input.content_document.is_some();
        let note = input.into_note()?;
        let mut connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let transaction = connection.transaction()?;
        insert_note_row(&transaction, &note, content_user_edited)?;
        attach_asset_rows(&transaction, note.id, asset_ids, "attachment")?;
        transaction.commit()?;
        Ok(note)
    }

    pub fn import_asset(
        &self,
        source_path: impl AsRef<Path>,
        object_root: impl AsRef<Path>,
        import_temp_root: impl AsRef<Path>,
    ) -> Result<Asset, StoreError> {
        let source_path = source_path.as_ref();
        let metadata = fs::metadata(source_path)?;
        if !metadata.is_file() {
            return Err(StoreError::InvalidAsset("source must be a regular file"));
        }
        if metadata.len() > MAX_ASSET_BYTES {
            return Err(StoreError::InvalidAsset(
                "file exceeds the 250 MiB import limit",
            ));
        }
        let original_name = source_path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.trim().is_empty())
            .ok_or(StoreError::InvalidAsset("file name is not valid UTF-8"))?
            .to_owned();
        if original_name.chars().count() > MAX_ASSET_NAME_CHARS {
            return Err(StoreError::InvalidAsset("file name is too long"));
        }

        fs::create_dir_all(import_temp_root.as_ref())?;
        let temporary_path = import_temp_root
            .as_ref()
            .join(format!("{}.part", Uuid::new_v4()));
        let mut source = File::open(source_path)?;
        let mut temporary = File::create(&temporary_path)?;
        let mut hasher = Sha256::new();
        let mut copied = 0_u64;
        let mut buffer = [0_u8; 64 * 1024];
        let copy_result = (|| -> Result<(), StoreError> {
            loop {
                let read = source.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                copied = copied.saturating_add(read as u64);
                if copied > MAX_ASSET_BYTES {
                    return Err(StoreError::InvalidAsset(
                        "file exceeds the 250 MiB import limit",
                    ));
                }
                hasher.update(&buffer[..read]);
                temporary.write_all(&buffer[..read])?;
            }
            temporary.sync_all()?;
            Ok(())
        })();
        if let Err(error) = copy_result {
            let _ = fs::remove_file(&temporary_path);
            return Err(error);
        }

        let sha256 = format!("{:x}", hasher.finalize());
        let relative_path = PathBuf::from("objects")
            .join("sha256")
            .join(&sha256[..2])
            .join(&sha256);
        let object_path = object_root.as_ref().join(&relative_path);
        if let Some(parent) = object_path.parent() {
            fs::create_dir_all(parent)?;
        }
        if object_path.exists() {
            fs::remove_file(&temporary_path)?;
        } else if let Err(error) = fs::rename(&temporary_path, &object_path) {
            if object_path.exists() {
                let _ = fs::remove_file(&temporary_path);
            } else {
                let _ = fs::remove_file(&temporary_path);
                return Err(StoreError::Io(error));
            }
        }

        let (kind, mime_type) = classify_asset(&original_name);
        let created_at = Utc::now();
        let object_path = relative_path.to_string_lossy().replace('\\', "/");
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        connection.execute(
            "INSERT INTO assets (
                id, sha256, original_name, mime_type, media_kind,
                byte_length, object_path, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(sha256, original_name) DO NOTHING",
            params![
                Uuid::new_v4().to_string(),
                &sha256,
                &original_name,
                &mime_type,
                asset_kind_label(&kind),
                copied,
                &object_path,
                created_at.to_rfc3339(),
            ],
        )?;
        connection
            .query_row(
                "SELECT id, sha256, original_name, mime_type, media_kind,
                    byte_length, object_path, created_at
             FROM assets WHERE sha256 = ?1 AND original_name = ?2",
                params![sha256, original_name],
                row_to_asset,
            )
            .map_err(StoreError::from)
    }

    pub fn create_asset_note(&self, input: CreateAssetNoteInput) -> Result<Note, StoreError> {
        let asset_ids = input.asset_ids.clone();
        let note = input.into_note()?;
        let mut connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let transaction = connection.transaction()?;
        insert_note_row(&transaction, &note, false)?;
        attach_asset_rows(&transaction, note.id, &asset_ids, "source")?;
        transaction.commit()?;
        Ok(note)
    }

    pub fn attach_assets(&self, note_id: Uuid, asset_ids: &[Uuid]) -> Result<(), StoreError> {
        let mut connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let transaction = connection.transaction()?;
        attach_asset_rows(&transaction, note_id, asset_ids, "attachment")?;
        transaction.commit()?;
        Ok(())
    }

    pub fn list_assets(&self, note_id: Uuid) -> Result<Vec<Asset>, StoreError> {
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let mut statement = connection.prepare(
            "SELECT a.id, a.sha256, a.original_name, a.mime_type, a.media_kind,
                    a.byte_length, a.object_path, a.created_at
             FROM note_assets na
             JOIN assets a ON a.id = na.asset_id
             WHERE na.note_id = ?1
             ORDER BY na.display_order, a.created_at",
        )?;
        let rows = statement.query_map(params![note_id.to_string()], row_to_asset)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::from)
    }

    pub fn get_asset(&self, asset_id: Uuid) -> Result<Option<Asset>, StoreError> {
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        connection
            .query_row(
                "SELECT id, sha256, original_name, mime_type, media_kind,
                        byte_length, object_path, created_at
                 FROM assets WHERE id = ?1",
                params![asset_id.to_string()],
                row_to_asset,
            )
            .optional()
            .map_err(StoreError::from)
    }

    pub fn purge_orphan_assets(
        &self,
        object_root: impl AsRef<Path>,
        created_before: DateTime<Utc>,
    ) -> Result<usize, StoreError> {
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let candidates = {
            let mut statement = connection.prepare(
                "SELECT a.id, a.object_path
                 FROM assets a
                 WHERE a.created_at < ?1
                   AND NOT EXISTS (
                       SELECT 1 FROM note_assets na WHERE na.asset_id = a.id
                   )",
            )?;
            let rows = statement.query_map(params![created_before.to_rfc3339()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };

        let mut purged = 0;
        for (asset_id, relative_path) in candidates {
            let relative_path = Path::new(&relative_path);
            if relative_path.is_absolute()
                || relative_path
                    .components()
                    .any(|component| !matches!(component, std::path::Component::Normal(_)))
            {
                continue;
            }
            let shared_object: bool = connection.query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM assets
                    WHERE object_path = ?1 AND id <> ?2
                 )",
                params![relative_path.to_string_lossy(), &asset_id],
                |row| row.get(0),
            )?;
            if !shared_object {
                let object_path = object_root.as_ref().join(relative_path);
                match fs::remove_file(&object_path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(_) => continue,
                }
            }
            purged += connection.execute(
                "DELETE FROM assets
                 WHERE id = ?1
                   AND NOT EXISTS (
                       SELECT 1 FROM note_assets na WHERE na.asset_id = assets.id
                   )",
                params![asset_id],
            )?;
        }
        Ok(purged)
    }

    pub fn attach_asset(&self, note_id: Uuid, asset_id: Uuid) -> Result<(), StoreError> {
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let changed = connection.execute(
            "INSERT INTO note_assets (note_id, asset_id, role, display_order)
             SELECT ?1, a.id, 'attachment',
                    COALESCE((SELECT MAX(display_order) + 1 FROM note_assets WHERE note_id = ?1), 0)
             FROM assets a
             WHERE a.id = ?2
             ON CONFLICT(note_id, asset_id) DO NOTHING",
            params![note_id.to_string(), asset_id.to_string()],
        )?;
        if changed == 0 {
            let exists: bool = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM assets WHERE id = ?1)",
                params![asset_id.to_string()],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(StoreError::InvalidAsset("asset does not exist"));
            }
        }
        Ok(())
    }

    pub fn detach_asset(&self, note_id: Uuid, asset_id: Uuid) -> Result<(), StoreError> {
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        connection.execute(
            "DELETE FROM note_assets WHERE note_id = ?1 AND asset_id = ?2",
            params![note_id.to_string(), asset_id.to_string()],
        )?;
        Ok(())
    }

    pub fn list(&self, limit: Option<usize>) -> Result<Vec<NoteSummary>, StoreError> {
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let mut statement = connection.prepare(
            "SELECT id, substr(COALESCE(
                        NULLIF(content_text, ''),
                        NULLIF(original_text, ''),
                        (SELECT a.original_name
                         FROM note_assets na JOIN assets a ON a.id = na.asset_id
                         WHERE na.note_id = notes.id
                         ORDER BY na.display_order LIMIT 1),
                        ''
                    ), 1, 180), purpose, ai_status,
                    source_app, created_at, updated_at
             FROM notes
             ORDER BY created_at DESC
             LIMIT ?1",
        )?;

        collect_summaries(&mut statement, params![normalize_limit(limit)])
    }

    /// Returns every note ID for explicit maintenance operations such as a
    /// user-requested semantic-index rebuild. Interactive lists remain capped.
    pub fn all_note_ids(&self) -> Result<Vec<Uuid>, StoreError> {
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let mut statement = connection.prepare("SELECT id FROM notes ORDER BY created_at ASC")?;
        let rows = statement.query_map([], |row| {
            let id: String = row.get(0)?;
            parse_uuid(id, 0)
        })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::from)
    }

    pub fn update(&self, id: Uuid, input: UpdateNoteInput) -> Result<Note, StoreError> {
        let (content_text, purpose, content_document) = input.into_parts()?;
        self.persist_working_copy(id, content_text, purpose, content_document, None)
    }

    pub fn update_with_assets(
        &self,
        id: Uuid,
        input: UpdateNoteWithAssetsInput,
    ) -> Result<Note, StoreError> {
        let (content_text, purpose, content_document, asset_ids) = input.into_parts()?;
        self.persist_working_copy(
            id,
            content_text,
            purpose,
            content_document,
            Some(&asset_ids),
        )
    }

    pub fn checkpoint(&self, id: Uuid, input: CheckpointNoteInput) -> Result<Note, StoreError> {
        let (content_text, purpose, content_document) = input.into_parts()?;
        self.persist_working_copy(id, content_text, purpose, content_document, None)
    }

    fn persist_working_copy(
        &self,
        id: Uuid,
        content_text: String,
        purpose: String,
        content_document: Option<ContentDocument>,
        asset_ids: Option<&[Uuid]>,
    ) -> Result<Note, StoreError> {
        let content_json = content_document
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let updated_at = Utc::now().to_rfc3339();
        let mut connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let transaction = connection.transaction()?;
        let changed = transaction.execute(
            "UPDATE notes
             SET content_text = ?1,
                  content_json = ?2,
                  purpose = ?3,
                  ai_summary = NULL,
                  ai_tags = '[]',
                  ai_status = 'not_configured',
                  ai_error_code = NULL,
                   ai_error_stage = NULL,
                   placement_json = NULL,
                   content_user_edited = 1,
                   updated_at = ?4
              WHERE id = ?5",
            params![
                content_text,
                content_json,
                purpose,
                updated_at,
                id.to_string()
            ],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(id));
        }

        transaction.execute(
            "DELETE FROM note_embeddings WHERE note_id = ?1",
            params![id.to_string()],
        )?;
        let structured_record_ids = {
            let mut statement = transaction
                .prepare("SELECT id FROM knowledge_records WHERE source_note_id = ?1")?;
            let rows = statement.query_map(params![id.to_string()], |row| {
                let record_id: String = row.get(0)?;
                parse_uuid(record_id, 0)
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        transaction.execute(
            "DELETE FROM knowledge_records WHERE source_note_id = ?1",
            params![id.to_string()],
        )?;
        if let Some(plan_json) = transaction
            .query_row(
                "SELECT plan_json FROM knowledge_plans WHERE plan_key = ?1",
                params![DEFAULT_PLAN_KEY],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        {
            let mut plan: KnowledgePlan = serde_json::from_str(&plan_json)?;
            plan.validate()?;
            let mut detached_ids = structured_record_ids.into_iter().collect::<HashSet<_>>();
            detached_ids.insert(id);
            plan.remove_records_and_prune(&detached_ids);
            let plan_json = serde_json::to_string(&plan)?;
            transaction.execute(
                "UPDATE knowledge_plans
                 SET plan_json = ?1, updated_at = ?2
                 WHERE plan_key = ?3",
                params![plan_json, &updated_at, DEFAULT_PLAN_KEY],
            )?;
        }

        if let Some(asset_ids) = asset_ids {
            transaction.execute(
                "DELETE FROM note_assets WHERE note_id = ?1",
                params![id.to_string()],
            )?;
            attach_asset_rows(&transaction, id, asset_ids, "attachment")?;
        }

        let note = transaction.query_row(
            "SELECT id, original_text, purpose, ai_summary, ai_tags, ai_status,
                    source_app, source_title, source_url, created_at, updated_at,
                    placement_json, ai_error_code, ai_error_stage, content_text, content_json
             FROM notes WHERE id = ?1",
            params![id.to_string()],
            row_to_note,
        )?;
        transaction.commit()?;
        Ok(note)
    }

    pub fn search(
        &self,
        query: &str,
        limit: Option<usize>,
    ) -> Result<Vec<NoteSummary>, StoreError> {
        let query = query.trim();
        if query.is_empty() {
            return self.list(limit);
        }

        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let limit = normalize_limit(limit);

        if query.chars().count() >= 3 {
            let fts_query = quote_fts(query);
            let mut statement = connection.prepare(
                "SELECT n.id, substr(COALESCE(
                            NULLIF(n.content_text, ''), NULLIF(n.original_text, ''),
                            (SELECT a.original_name
                             FROM note_assets na JOIN assets a ON a.id = na.asset_id
                             WHERE na.note_id = n.id
                             ORDER BY na.display_order LIMIT 1), ''
                        ), 1, 180), n.purpose,
                        n.ai_status, n.source_app, n.created_at, n.updated_at
                 FROM notes_fts
                 JOIN notes n ON n.rowid = notes_fts.rowid
                 WHERE notes_fts MATCH ?1
                 ORDER BY bm25(notes_fts, 0.4, 1.0, 4.0, 1.5, 2.0), n.created_at DESC
                 LIMIT ?2",
            )?;
            let mut notes = collect_summaries(&mut statement, params![&fts_query, limit])?;
            if notes.len() < limit {
                let mut structured_statement = connection.prepare(
                    "SELECT n.id, substr(COALESCE(
                                NULLIF(n.content_text, ''), NULLIF(n.original_text, ''),
                                (SELECT a.original_name
                                 FROM note_assets na JOIN assets a ON a.id = na.asset_id
                                 WHERE na.note_id = n.id
                                 ORDER BY na.display_order LIMIT 1), ''
                            ), 1, 180), n.purpose,
                            n.ai_status, n.source_app, n.created_at, n.updated_at
                     FROM knowledge_records_fts
                     JOIN knowledge_records r ON r.rowid = knowledge_records_fts.rowid
                     JOIN notes n ON n.id = r.source_note_id
                     WHERE knowledge_records_fts MATCH ?1
                     ORDER BY bm25(knowledge_records_fts, 3.0, 2.0, 1.5, 1.0),
                              n.created_at DESC
                     LIMIT ?2",
                )?;
                let structured = collect_summaries(
                    &mut structured_statement,
                    params![
                        &fts_query,
                        limit.saturating_mul(MAX_STRUCTURED_RECORDS_PER_NOTE)
                    ],
                )?;
                let mut seen = notes.iter().map(|note| note.id).collect::<HashSet<_>>();
                for note in structured {
                    if seen.insert(note.id) {
                        notes.push(note);
                        if notes.len() == limit {
                            break;
                        }
                    }
                }
            }
            if notes.len() < limit {
                let fallback = search_like(&connection, query, limit)?;
                let mut seen = notes.iter().map(|note| note.id).collect::<HashSet<_>>();
                for note in fallback {
                    if seen.insert(note.id) {
                        notes.push(note);
                        if notes.len() == limit {
                            break;
                        }
                    }
                }
            }
            if !notes.is_empty() {
                return Ok(notes);
            }
        }

        search_like(&connection, query, limit)
    }

    pub fn get(&self, id: Uuid) -> Result<Option<Note>, StoreError> {
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let mut statement = connection.prepare(
            "SELECT id, original_text, purpose, ai_summary, ai_tags, ai_status,
                    source_app, source_title, source_url, created_at, updated_at,
                    placement_json, ai_error_code, ai_error_stage, content_text, content_json
             FROM notes WHERE id = ?1",
        )?;
        statement
            .query_row(params![id.to_string()], row_to_note)
            .optional()
            .map_err(StoreError::from)
    }

    pub fn get_ai_settings(&self) -> Result<Option<AiSettings>, StoreError> {
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let json = connection
            .query_row(
                "SELECT json_value FROM app_settings WHERE setting_key = ?1",
                params![AI_SETTINGS_KEY],
                |row| row.get::<_, String>(0),
            )
            .optional()?;

        json.map(|json| {
            let settings: AiSettings = serde_json::from_str(&json)?;
            settings.validate()?;
            Ok(settings)
        })
        .transpose()
    }

    pub fn save_ai_settings(&self, settings: &AiSettings) -> Result<(), StoreError> {
        settings.validate()?;
        let json = serde_json::to_string(settings)?;
        let updated_at = Utc::now().to_rfc3339();
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        connection.execute(
            "INSERT INTO app_settings (setting_key, json_value, secret_blob, updated_at)
             VALUES (?1, ?2, NULL, ?3)
             ON CONFLICT(setting_key) DO UPDATE SET
                 json_value = excluded.json_value,
                 secret_blob = NULL,
                 updated_at = excluded.updated_at",
            params![AI_SETTINGS_KEY, json, updated_at],
        )?;
        Ok(())
    }

    pub fn get_general_settings(&self) -> Result<GeneralSettings, StoreError> {
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let json = connection
            .query_row(
                "SELECT json_value FROM app_settings WHERE setting_key = ?1",
                params![GENERAL_SETTINGS_KEY],
                |row| row.get::<_, String>(0),
            )
            .optional()?;

        json.map(|json| {
            let settings: GeneralSettings = serde_json::from_str(&json)?;
            settings.validate()?;
            Ok(settings)
        })
        .transpose()
        .map(|settings| settings.unwrap_or_default())
    }

    pub fn save_general_settings(&self, settings: &GeneralSettings) -> Result<(), StoreError> {
        settings.validate()?;
        let json = serde_json::to_string(settings)?;
        let updated_at = Utc::now().to_rfc3339();
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        connection.execute(
            "INSERT INTO app_settings (setting_key, json_value, secret_blob, updated_at)
             VALUES (?1, ?2, NULL, ?3)
             ON CONFLICT(setting_key) DO UPDATE SET
                 json_value = excluded.json_value,
                 secret_blob = NULL,
                 updated_at = excluded.updated_at",
            params![GENERAL_SETTINGS_KEY, json, updated_at],
        )?;
        Ok(())
    }

    /// Stores credentials as uninterpreted bytes. This method never serializes,
    /// inspects, or logs the blob.
    pub fn save_ai_secret(&self, secret: &[u8]) -> Result<(), StoreError> {
        let updated_at = Utc::now().to_rfc3339();
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        connection.execute(
            "INSERT INTO app_settings (setting_key, json_value, secret_blob, updated_at)
             VALUES (?1, NULL, ?2, ?3)
             ON CONFLICT(setting_key) DO UPDATE SET
                 json_value = NULL,
                 secret_blob = excluded.secret_blob,
                 updated_at = excluded.updated_at",
            params![AI_SECRET_KEY, secret, updated_at],
        )?;
        Ok(())
    }

    pub fn get_ai_secret(&self) -> Result<Option<Vec<u8>>, StoreError> {
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        connection
            .query_row(
                "SELECT secret_blob FROM app_settings WHERE setting_key = ?1",
                params![AI_SECRET_KEY],
                |row| row.get(0),
            )
            .optional()
            .map_err(StoreError::from)
    }

    pub fn clear_ai_secret(&self) -> Result<(), StoreError> {
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        connection.execute(
            "DELETE FROM app_settings WHERE setting_key = ?1",
            params![AI_SECRET_KEY],
        )?;
        Ok(())
    }

    pub fn save_embedding_secret(&self, secret: &[u8]) -> Result<(), StoreError> {
        let updated_at = Utc::now().to_rfc3339();
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        connection.execute(
            "INSERT INTO app_settings (setting_key, json_value, secret_blob, updated_at)
             VALUES (?1, NULL, ?2, ?3)
             ON CONFLICT(setting_key) DO UPDATE SET
                 json_value = NULL,
                 secret_blob = excluded.secret_blob,
                 updated_at = excluded.updated_at",
            params![EMBEDDING_SECRET_KEY, secret, updated_at],
        )?;
        Ok(())
    }

    pub fn get_embedding_secret(&self) -> Result<Option<Vec<u8>>, StoreError> {
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        connection
            .query_row(
                "SELECT secret_blob FROM app_settings WHERE setting_key = ?1",
                params![EMBEDDING_SECRET_KEY],
                |row| row.get(0),
            )
            .optional()
            .map_err(StoreError::from)
    }

    pub fn clear_embedding_secret(&self) -> Result<(), StoreError> {
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        connection.execute(
            "DELETE FROM app_settings WHERE setting_key = ?1",
            params![EMBEDDING_SECRET_KEY],
        )?;
        Ok(())
    }

    pub fn get_knowledge_plan(&self) -> Result<Option<KnowledgePlan>, StoreError> {
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let json = connection
            .query_row(
                "SELECT plan_json FROM knowledge_plans WHERE plan_key = ?1",
                params![DEFAULT_PLAN_KEY],
                |row| row.get::<_, String>(0),
            )
            .optional()?;

        json.map(|json| {
            let plan: KnowledgePlan = serde_json::from_str(&json)?;
            plan.validate()?;
            Ok(plan)
        })
        .transpose()
    }

    pub fn list_knowledge_records(&self) -> Result<Vec<StructuredKnowledgeRecord>, StoreError> {
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let mut statement = connection.prepare(
            "SELECT id, source_note_id, title, content, record_type,
                    fields_json, tags_json, placement_json
             FROM knowledge_records
             ORDER BY created_at ASC, id ASC",
        )?;
        let rows = statement.query_map([], row_to_knowledge_record)?;
        let records = rows.collect::<Result<Vec<_>, _>>()?;
        for record in &records {
            record.validate()?;
        }
        Ok(records)
    }

    pub fn knowledge_record_ids_for_notes(
        &self,
        note_ids: &[Uuid],
    ) -> Result<Vec<Uuid>, StoreError> {
        if note_ids.is_empty() {
            return Ok(Vec::new());
        }
        let selected = note_ids.iter().map(Uuid::to_string).collect::<HashSet<_>>();
        let placeholders = sql_placeholders(selected.len());
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let mut statement = connection.prepare(&format!(
            "SELECT id FROM knowledge_records WHERE source_note_id IN ({placeholders})"
        ))?;
        let rows = statement.query_map(rusqlite::params_from_iter(selected.iter()), |row| {
            let id: String = row.get(0)?;
            parse_uuid(id, 0)
        })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::from)
    }

    pub fn knowledge_record_placement_for_note(
        &self,
        note_id: Uuid,
    ) -> Result<Option<NotePlacement>, StoreError> {
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let placement_json = connection
            .query_row(
                "SELECT placement_json
                 FROM knowledge_records
                 WHERE source_note_id = ?1
                 ORDER BY created_at ASC, id ASC
                 LIMIT 1",
                params![note_id.to_string()],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        placement_json
            .map(|json| serde_json::from_str(&json).map_err(StoreError::from))
            .transpose()
    }

    pub fn save_knowledge_plan(&self, plan: &KnowledgePlan) -> Result<(), StoreError> {
        plan.validate()?;
        let json = serde_json::to_string(plan)?;
        let updated_at = Utc::now().to_rfc3339();
        let mut connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let transaction = connection.transaction()?;
        validate_plan_references(&transaction, plan)?;
        validate_all_knowledge_records_referenced(&transaction, plan)?;
        upsert_knowledge_plan(&transaction, &json, &updated_at)?;
        transaction.commit()?;
        Ok(())
    }

    pub fn update_ai_status(&self, id: Uuid, status: AiStatus) -> Result<Note, StoreError> {
        let updated_at = Utc::now().to_rfc3339();
        let mut connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let transaction = connection.transaction()?;
        let changed = transaction.execute(
            "UPDATE notes
             SET ai_status = ?1,
                 ai_error_code = NULL,
                 ai_error_stage = NULL,
                 updated_at = ?2
             WHERE id = ?3",
            params![status.as_str(), updated_at, id.to_string()],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(id));
        }
        let note = query_note(&transaction, id)?;
        transaction.commit()?;
        Ok(note)
    }

    /// Marks an AI job as failed using only validated, non-sensitive machine
    /// identifiers. Provider messages and response bodies are never stored.
    pub fn mark_ai_failed(&self, id: Uuid, stage: &str, code: &str) -> Result<Note, StoreError> {
        validate_ai_failure_identifiers(stage, code)?;
        let updated_at = Utc::now().to_rfc3339();
        let mut connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let transaction = connection.transaction()?;
        let changed = transaction.execute(
            "UPDATE notes
             SET ai_status = 'failed',
                 ai_error_code = ?1,
                 ai_error_stage = ?2,
                 updated_at = ?3
             WHERE id = ?4",
            params![code, stage, updated_at, id.to_string()],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(id));
        }
        let note = query_note(&transaction, id)?;
        transaction.commit()?;
        Ok(note)
    }

    /// Marks work that could not survive a process exit as failed while
    /// keeping the locally saved note intact and available for retry.
    pub fn recover_interrupted_ai_jobs(&self) -> Result<usize, StoreError> {
        let updated_at = Utc::now().to_rfc3339();
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        connection
            .execute(
                "UPDATE notes
                 SET ai_status = 'failed',
                     ai_error_code = 'interrupted',
                     ai_error_stage = 'runtime',
                     updated_at = ?1
                 WHERE ai_status IN ('queued', 'processing')",
                params![updated_at],
            )
            .map_err(StoreError::from)
    }

    /// Commits all AI-authored fields and the complete recursive plan in one
    /// SQLite transaction so a note can never point at a half-written plan.
    pub fn apply_ai_planning(
        &self,
        id: Uuid,
        mut result: AiPlanningResult,
    ) -> Result<Note, StoreError> {
        let mut connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let transaction = connection.transaction()?;
        let structured_record_ids = {
            let mut statement = transaction
                .prepare("SELECT id FROM knowledge_records WHERE source_note_id = ?1")?;
            let rows = statement.query_map(params![id.to_string()], |row| {
                let record_id: String = row.get(0)?;
                parse_uuid(record_id, 0)
            })?;
            rows.collect::<Result<HashSet<_>, _>>()?
        };
        result.plan.remove_records_and_prune(&structured_record_ids);
        result.validate_for(id)?;
        let tags_json = serde_json::to_string(&result.tags)?;
        let content_json = result
            .content_document
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let placement_json = serde_json::to_string(&result.placement)?;
        let plan_json = serde_json::to_string(&result.plan)?;
        let updated_at = Utc::now().to_rfc3339();

        let changed = transaction.execute(
            "UPDATE notes
             SET ai_summary = ?1,
                  ai_tags = ?2,
                  content_text = CASE
                      WHEN content_user_edited = 0 THEN COALESCE(?3, content_text)
                      ELSE content_text
                  END,
                  content_json = CASE
                      WHEN content_user_edited = 0 THEN COALESCE(?4, content_json)
                      ELSE content_json
                  END,
                  ai_status = 'completed',
                  ai_error_code = NULL,
                  ai_error_stage = NULL,
                  placement_json = ?5,
                 updated_at = ?6
             WHERE id = ?7",
            params![
                result.summary,
                tags_json,
                result.content_text,
                content_json,
                placement_json,
                &updated_at,
                id.to_string()
            ],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(id));
        }
        transaction.execute(
            "DELETE FROM knowledge_records WHERE source_note_id = ?1",
            params![id.to_string()],
        )?;
        validate_plan_references(&transaction, &result.plan)?;
        validate_all_knowledge_records_referenced(&transaction, &result.plan)?;
        upsert_knowledge_plan(&transaction, &plan_json, &updated_at)?;
        let note = query_note(&transaction, id)?;
        transaction.commit()?;
        Ok(note)
    }

    /// Atomically replaces the selected notes' derived records and shared plan.
    /// Original text, purpose, summaries and tags remain untouched. A source
    /// note has no single placement after it is split into independently placed
    /// records, so its legacy placement is cleared in the same transaction.
    pub fn apply_knowledge_replan(
        &self,
        note_ids: &[Uuid],
        result: &KnowledgeReplanResult,
    ) -> Result<usize, StoreError> {
        result.validate_for(note_ids)?;
        let plan_json = serde_json::to_string(&result.plan)?;
        let updated_at = Utc::now().to_rfc3339();
        let mut connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let transaction = connection.transaction()?;

        for note_id in note_ids {
            transaction.execute(
                "DELETE FROM knowledge_records WHERE source_note_id = ?1",
                params![note_id.to_string()],
            )?;
        }
        for record in &result.records {
            let fields_json = serde_json::to_string(&record.fields)?;
            let tags_json = serde_json::to_string(&record.tags)?;
            let placement_json = serde_json::to_string(&record.placement)?;
            transaction.execute(
                "INSERT INTO knowledge_records (
                    id, source_note_id, title, content, record_type,
                    fields_json, tags_json, placement_json, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    record.id.to_string(),
                    record.source_note_id.to_string(),
                    record.title,
                    record.content,
                    record.record_type,
                    fields_json,
                    tags_json,
                    placement_json,
                    &updated_at,
                    &updated_at,
                ],
            )?;
        }

        for note_id in note_ids {
            let changed = transaction.execute(
                "UPDATE notes
                 SET placement_json = NULL,
                     updated_at = ?1
                 WHERE id = ?2",
                params![&updated_at, note_id.to_string()],
            )?;
            if changed == 0 {
                return Err(StoreError::NotFound(*note_id));
            }
        }

        validate_plan_references(&transaction, &result.plan)?;
        validate_all_knowledge_records_referenced(&transaction, &result.plan)?;
        upsert_knowledge_plan(&transaction, &plan_json, &updated_at)?;
        transaction.commit()?;
        Ok(result.records.len())
    }

    /// Atomically replaces all fragments for one note/model pair. Fragment
    /// text is stored exactly as supplied; only trimmed views are validated.
    pub fn save_embeddings(
        &self,
        note_id: Uuid,
        embedding_model: &str,
        fragments: &[EmbeddingFragment],
    ) -> Result<(), StoreError> {
        validate_embedding_model(embedding_model)?;
        validate_fragments(fragments)?;
        let updated_at = Utc::now().to_rfc3339();
        let mut connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let transaction = connection.transaction()?;

        let note_exists = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM notes WHERE id = ?1)",
            params![note_id.to_string()],
            |row| row.get::<_, bool>(0),
        )?;
        if !note_exists {
            return Err(StoreError::NotFound(note_id));
        }

        transaction.execute(
            "DELETE FROM note_embeddings
             WHERE note_id = ?1 AND embedding_model = ?2",
            params![note_id.to_string(), embedding_model],
        )?;
        for fragment in fragments {
            let embedding_blob = encode_f32(&fragment.vector);
            transaction.execute(
                "INSERT INTO note_embeddings (
                    note_id, fragment_id, fragment_text, embedding_model,
                    dimensions, embedding, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    note_id.to_string(),
                    fragment.fragment_id,
                    fragment.text,
                    embedding_model,
                    fragment.vector.len(),
                    embedding_blob,
                    &updated_at,
                ],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn search_embeddings(
        &self,
        embedding_model: &str,
        query_vector: &[f32],
        max_cosine_distance: Option<f32>,
        limit: Option<usize>,
    ) -> Result<Vec<SemanticMatch>, StoreError> {
        validate_embedding_model(embedding_model)?;
        validate_vector(query_vector)?;
        if max_cosine_distance
            .is_some_and(|distance| !distance.is_finite() || !(0.0..=2.0).contains(&distance))
        {
            return Err(StoreError::InvalidEmbedding(
                "maximum cosine distance must be finite and between 0 and 2",
            ));
        }

        let query_blob = encode_f32(query_vector);
        let connection = self.connection.lock().map_err(|_| StoreError::Poisoned)?;
        let mut statement = connection.prepare(
            "SELECT note_id, fragment_id, fragment_text, cosine_distance
             FROM (
                 SELECT note_id,
                        fragment_id,
                        fragment_text,
                        vec_distance_cosine(embedding, ?1) AS cosine_distance
                 FROM note_embeddings
                 WHERE embedding_model = ?2 AND dimensions = ?3
             )
             WHERE ?4 IS NULL OR cosine_distance <= ?4
             ORDER BY cosine_distance ASC, note_id ASC, fragment_id ASC
             LIMIT ?5",
        )?;
        let rows = statement.query_map(
            params![
                query_blob,
                embedding_model,
                query_vector.len(),
                max_cosine_distance,
                normalize_limit(limit),
            ],
            |row| {
                let note_id: String = row.get(0)?;
                let cosine_distance: f64 = row.get(3)?;
                Ok(SemanticMatch {
                    note_id: parse_uuid(note_id, 0)?,
                    fragment_id: row.get(1)?,
                    text: row.get(2)?,
                    cosine_distance: cosine_distance as f32,
                })
            },
        )?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::from)
    }
}

fn migrate(connection: &mut Connection) -> Result<(), StoreError> {
    let mut current_version: i64 =
        connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if current_version > SCHEMA_VERSION {
        return Err(StoreError::UnsupportedSchemaVersion {
            found: current_version,
            supported: SCHEMA_VERSION,
        });
    }

    if current_version == 0 {
        migrate_to_v1(connection)?;
        current_version = 1;
    }
    if current_version == 1 {
        migrate_to_v2(connection)?;
        current_version = 2;
    }
    if current_version == 2 {
        migrate_to_v3(connection)?;
        current_version = 3;
    }
    if current_version == 3 {
        migrate_to_v4(connection)?;
        current_version = 4;
    }
    if current_version == 4 {
        migrate_to_v5(connection)?;
        current_version = 5;
    }
    if current_version == 5 {
        migrate_to_v6(connection)?;
        current_version = 6;
    }
    if current_version == 6 {
        migrate_to_v7(connection)?;
        current_version = 7;
    }
    if current_version == 7 {
        migrate_to_v8(connection)?;
    }
    Ok(())
}

fn migrate_to_v1(connection: &mut Connection) -> Result<(), StoreError> {
    let transaction = connection.transaction()?;
    transaction.execute_batch(
        "CREATE TABLE IF NOT EXISTS notes (
            id TEXT PRIMARY KEY NOT NULL,
            original_text TEXT NOT NULL,
            purpose TEXT NOT NULL,
            ai_summary TEXT,
            ai_tags TEXT NOT NULL DEFAULT '[]',
            ai_status TEXT NOT NULL,
            source_app TEXT,
            source_title TEXT,
            source_url TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_notes_created_at ON notes(created_at DESC);

        CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(
            original_text,
            purpose,
            ai_summary,
            ai_tags,
            content='notes',
            content_rowid='rowid',
            tokenize='trigram'
        );

        CREATE TRIGGER IF NOT EXISTS notes_after_insert AFTER INSERT ON notes BEGIN
            INSERT INTO notes_fts(rowid, original_text, purpose, ai_summary, ai_tags)
            VALUES (new.rowid, new.original_text, new.purpose, new.ai_summary, new.ai_tags);
        END;

        CREATE TRIGGER IF NOT EXISTS notes_after_delete AFTER DELETE ON notes BEGIN
            INSERT INTO notes_fts(notes_fts, rowid, original_text, purpose, ai_summary, ai_tags)
            VALUES ('delete', old.rowid, old.original_text, old.purpose, old.ai_summary, old.ai_tags);
        END;

        CREATE TRIGGER IF NOT EXISTS notes_after_update AFTER UPDATE ON notes BEGIN
            INSERT INTO notes_fts(notes_fts, rowid, original_text, purpose, ai_summary, ai_tags)
            VALUES ('delete', old.rowid, old.original_text, old.purpose, old.ai_summary, old.ai_tags);
            INSERT INTO notes_fts(rowid, original_text, purpose, ai_summary, ai_tags)
            VALUES (new.rowid, new.original_text, new.purpose, new.ai_summary, new.ai_tags);
        END;

        INSERT INTO notes_fts(notes_fts) VALUES ('rebuild');",
    )?;
    transaction.pragma_update(None, "user_version", 1)?;
    transaction.commit()?;
    Ok(())
}

fn migrate_to_v2(connection: &mut Connection) -> Result<(), StoreError> {
    let transaction = connection.transaction()?;
    transaction.execute_batch(
        "ALTER TABLE notes ADD COLUMN placement_json TEXT;

        CREATE TABLE app_settings (
            setting_key TEXT PRIMARY KEY NOT NULL,
            json_value TEXT,
            secret_blob BLOB,
            updated_at TEXT NOT NULL,
            CHECK ((json_value IS NULL) <> (secret_blob IS NULL))
        );

        CREATE TABLE knowledge_plans (
            plan_key TEXT PRIMARY KEY NOT NULL,
            plan_json TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE note_embeddings (
            note_id TEXT NOT NULL,
            fragment_id TEXT NOT NULL,
            fragment_text TEXT NOT NULL,
            embedding_model TEXT NOT NULL,
            dimensions INTEGER NOT NULL CHECK (dimensions > 0),
            embedding BLOB NOT NULL,
            updated_at TEXT NOT NULL,
            PRIMARY KEY (note_id, embedding_model, fragment_id),
            FOREIGN KEY (note_id) REFERENCES notes(id) ON DELETE CASCADE,
            CHECK (length(embedding) = dimensions * 4)
        );

        CREATE INDEX idx_note_embeddings_lookup
            ON note_embeddings(embedding_model, dimensions);",
    )?;
    transaction.pragma_update(None, "user_version", 2)?;
    transaction.commit()?;
    Ok(())
}

fn migrate_to_v3(connection: &mut Connection) -> Result<(), StoreError> {
    let transaction = connection.transaction()?;
    transaction.execute_batch(
        "ALTER TABLE notes ADD COLUMN ai_error_code TEXT
             CHECK (ai_error_code IS NULL OR (
                 length(ai_error_code) BETWEEN 1 AND 64
                 AND ai_error_code NOT GLOB '*[^a-z0-9_-]*'
             ));
         ALTER TABLE notes ADD COLUMN ai_error_stage TEXT
             CHECK (ai_error_stage IS NULL OR (
                 length(ai_error_stage) BETWEEN 1 AND 64
                 AND ai_error_stage NOT GLOB '*[^a-z0-9_-]*'
             ));",
    )?;
    transaction.pragma_update(None, "user_version", 3)?;
    transaction.commit()?;
    Ok(())
}

fn migrate_to_v4(connection: &mut Connection) -> Result<(), StoreError> {
    let transaction = connection.transaction()?;
    transaction.execute_batch(
        "CREATE TABLE knowledge_records (
            id TEXT PRIMARY KEY NOT NULL,
            source_note_id TEXT NOT NULL,
            title TEXT NOT NULL,
            content TEXT NOT NULL,
            record_type TEXT NOT NULL,
            fields_json TEXT NOT NULL DEFAULT '{}',
            tags_json TEXT NOT NULL DEFAULT '[]',
            placement_json TEXT NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            FOREIGN KEY (source_note_id) REFERENCES notes(id) ON DELETE CASCADE
        );

        CREATE INDEX idx_knowledge_records_source
            ON knowledge_records(source_note_id);

        CREATE VIRTUAL TABLE knowledge_records_fts USING fts5(
            title,
            content,
            tags_json,
            fields_json,
            content='knowledge_records',
            content_rowid='rowid',
            tokenize='trigram'
        );

        CREATE TRIGGER knowledge_records_after_insert
        AFTER INSERT ON knowledge_records BEGIN
            INSERT INTO knowledge_records_fts(rowid, title, content, tags_json, fields_json)
            VALUES (new.rowid, new.title, new.content, new.tags_json, new.fields_json);
        END;

        CREATE TRIGGER knowledge_records_after_delete
        AFTER DELETE ON knowledge_records BEGIN
            INSERT INTO knowledge_records_fts(
                knowledge_records_fts, rowid, title, content, tags_json, fields_json
            ) VALUES (
                'delete', old.rowid, old.title, old.content, old.tags_json, old.fields_json
            );
        END;

        CREATE TRIGGER knowledge_records_after_update
        AFTER UPDATE ON knowledge_records BEGIN
            INSERT INTO knowledge_records_fts(
                knowledge_records_fts, rowid, title, content, tags_json, fields_json
            ) VALUES (
                'delete', old.rowid, old.title, old.content, old.tags_json, old.fields_json
            );
            INSERT INTO knowledge_records_fts(rowid, title, content, tags_json, fields_json)
            VALUES (new.rowid, new.title, new.content, new.tags_json, new.fields_json);
        END;",
    )?;
    transaction.pragma_update(None, "user_version", 4)?;
    transaction.commit()?;
    Ok(())
}

fn migrate_to_v5(connection: &mut Connection) -> Result<(), StoreError> {
    let transaction = connection.transaction()?;
    transaction.execute_batch(
        "ALTER TABLE notes ADD COLUMN content_text TEXT NOT NULL DEFAULT '';
         ALTER TABLE notes ADD COLUMN content_json TEXT;
         UPDATE notes SET content_text = original_text WHERE content_text = '';

         DROP TRIGGER IF EXISTS notes_after_insert;
         DROP TRIGGER IF EXISTS notes_after_delete;
         DROP TRIGGER IF EXISTS notes_after_update;
         DROP TABLE IF EXISTS notes_fts;

         CREATE VIRTUAL TABLE notes_fts USING fts5(
             original_text,
             content_text,
             purpose,
             ai_summary,
             ai_tags,
             content='notes',
             content_rowid='rowid',
             tokenize='trigram'
         );

         CREATE TRIGGER notes_after_insert AFTER INSERT ON notes BEGIN
             INSERT INTO notes_fts(
                 rowid, original_text, content_text, purpose, ai_summary, ai_tags
             ) VALUES (
                 new.rowid, new.original_text, new.content_text,
                 new.purpose, new.ai_summary, new.ai_tags
             );
         END;

         CREATE TRIGGER notes_after_delete AFTER DELETE ON notes BEGIN
             INSERT INTO notes_fts(
                 notes_fts, rowid, original_text, content_text, purpose, ai_summary, ai_tags
             ) VALUES (
                 'delete', old.rowid, old.original_text, old.content_text,
                 old.purpose, old.ai_summary, old.ai_tags
             );
         END;

         CREATE TRIGGER notes_after_update AFTER UPDATE ON notes BEGIN
             INSERT INTO notes_fts(
                 notes_fts, rowid, original_text, content_text, purpose, ai_summary, ai_tags
             ) VALUES (
                 'delete', old.rowid, old.original_text, old.content_text,
                 old.purpose, old.ai_summary, old.ai_tags
             );
             INSERT INTO notes_fts(
                 rowid, original_text, content_text, purpose, ai_summary, ai_tags
             ) VALUES (
                 new.rowid, new.original_text, new.content_text,
                 new.purpose, new.ai_summary, new.ai_tags
             );
         END;

         INSERT INTO notes_fts(notes_fts) VALUES ('rebuild');",
    )?;
    transaction.pragma_update(None, "user_version", 5)?;
    transaction.commit()?;
    Ok(())
}

fn migrate_to_v6(connection: &mut Connection) -> Result<(), StoreError> {
    let transaction = connection.transaction()?;
    transaction.execute_batch(
        "ALTER TABLE notes ADD COLUMN content_user_edited INTEGER NOT NULL DEFAULT 0
             CHECK (content_user_edited IN (0, 1));
         UPDATE notes
            SET content_user_edited = CASE
                WHEN content_json IS NOT NULL OR content_text <> original_text THEN 1
                ELSE 0
            END;",
    )?;
    transaction.pragma_update(None, "user_version", 6)?;
    transaction.commit()?;
    Ok(())
}

fn migrate_to_v7(connection: &mut Connection) -> Result<(), StoreError> {
    let transaction = connection.transaction()?;
    transaction.execute_batch(
        "CREATE TABLE assets (
            id TEXT PRIMARY KEY NOT NULL,
            sha256 TEXT NOT NULL
                CHECK (length(sha256) = 64 AND sha256 NOT GLOB '*[^0-9a-f]*'),
            original_name TEXT NOT NULL CHECK (length(original_name) BETWEEN 1 AND 512),
            mime_type TEXT NOT NULL CHECK (length(mime_type) BETWEEN 1 AND 200),
            media_kind TEXT NOT NULL CHECK (media_kind IN ('image', 'document', 'file')),
            byte_length INTEGER NOT NULL CHECK (byte_length >= 0),
            object_path TEXT NOT NULL,
            created_at TEXT NOT NULL,
            UNIQUE (sha256, original_name)
        );

        CREATE INDEX idx_assets_sha256 ON assets(sha256);
        CREATE INDEX idx_assets_object_path ON assets(object_path);

        CREATE TABLE note_assets (
            note_id TEXT NOT NULL,
            asset_id TEXT NOT NULL,
            role TEXT NOT NULL DEFAULT 'source'
                CHECK (role IN ('source', 'attachment', 'inline')),
            display_order INTEGER NOT NULL DEFAULT 0 CHECK (display_order >= 0),
            caption TEXT NOT NULL DEFAULT '' CHECK (length(caption) <= 2000),
            include_in_ai_context INTEGER NOT NULL DEFAULT 1
                CHECK (include_in_ai_context IN (0, 1)),
            PRIMARY KEY (note_id, asset_id),
            FOREIGN KEY (note_id) REFERENCES notes(id) ON DELETE CASCADE,
            FOREIGN KEY (asset_id) REFERENCES assets(id) ON DELETE RESTRICT
        );

        CREATE INDEX idx_note_assets_asset ON note_assets(asset_id);
        CREATE INDEX idx_note_assets_order ON note_assets(note_id, display_order);

        CREATE TABLE asset_derivatives (
            asset_id TEXT NOT NULL,
            derivative_kind TEXT NOT NULL,
            engine TEXT NOT NULL,
            engine_version TEXT NOT NULL,
            status TEXT NOT NULL CHECK (status IN ('queued', 'processing', 'ready', 'failed')),
            metadata_json TEXT,
            error_code TEXT,
            updated_at TEXT NOT NULL,
            PRIMARY KEY (asset_id, derivative_kind, engine, engine_version),
            FOREIGN KEY (asset_id) REFERENCES assets(id) ON DELETE CASCADE
        );

        CREATE TABLE asset_fragments (
            id TEXT PRIMARY KEY NOT NULL,
            asset_id TEXT NOT NULL,
            sequence INTEGER NOT NULL CHECK (sequence >= 0),
            locator_json TEXT NOT NULL DEFAULT '{}',
            text TEXT NOT NULL,
            parser_version TEXT NOT NULL,
            created_at TEXT NOT NULL,
            FOREIGN KEY (asset_id) REFERENCES assets(id) ON DELETE CASCADE,
            UNIQUE (asset_id, sequence, parser_version)
        );",
    )?;
    transaction.pragma_update(None, "user_version", 7)?;
    transaction.commit()?;
    Ok(())
}

fn migrate_to_v8(connection: &mut Connection) -> Result<(), StoreError> {
    // Early attachment previews used a UNIQUE(sha256) asset table. Rebuild it
    // even when the current table already has the desired constraint so every
    // v7 database can safely store different source names for the same object.
    // Foreign-key enforcement must be disabled before the transaction because
    // SQLite cannot change it while a transaction is active.
    connection.pragma_update(None, "foreign_keys", "OFF")?;
    let migration_result = (|| -> Result<(), StoreError> {
        let transaction = connection.transaction()?;
        transaction.execute_batch(
            "DROP INDEX IF EXISTS idx_assets_sha256;
             DROP INDEX IF EXISTS idx_assets_object_path;

             CREATE TABLE assets_v8 (
                 id TEXT PRIMARY KEY NOT NULL,
                 sha256 TEXT NOT NULL
                     CHECK (length(sha256) = 64 AND sha256 NOT GLOB '*[^0-9a-f]*'),
                 original_name TEXT NOT NULL CHECK (length(original_name) BETWEEN 1 AND 512),
                 mime_type TEXT NOT NULL CHECK (length(mime_type) BETWEEN 1 AND 200),
                 media_kind TEXT NOT NULL CHECK (media_kind IN ('image', 'document', 'file')),
                 byte_length INTEGER NOT NULL CHECK (byte_length >= 0),
                 object_path TEXT NOT NULL,
                 created_at TEXT NOT NULL,
                 UNIQUE (sha256, original_name)
             );

             INSERT INTO assets_v8 (
                 id, sha256, original_name, mime_type, media_kind,
                 byte_length, object_path, created_at
             )
             SELECT id, sha256, original_name, mime_type, media_kind,
                    byte_length, object_path, created_at
               FROM assets;

             DROP TABLE assets;
             ALTER TABLE assets_v8 RENAME TO assets;
             CREATE INDEX idx_assets_sha256 ON assets(sha256);
             CREATE INDEX idx_assets_object_path ON assets(object_path);",
        )?;
        transaction.pragma_update(None, "user_version", 8)?;
        transaction.commit()?;
        Ok(())
    })();
    let foreign_keys_result = connection.pragma_update(None, "foreign_keys", "ON");
    migration_result?;
    foreign_keys_result?;

    let has_violation = {
        let mut statement = connection.prepare("PRAGMA foreign_key_check")?;
        let mut rows = statement.query([])?;
        rows.next()?.is_some()
    };
    if has_violation {
        return Err(StoreError::MigrationIntegrity(
            "attachment migration produced dangling references",
        ));
    }
    Ok(())
}

fn register_sqlite_vec() -> Result<(), StoreError> {
    static REGISTRATION_RESULT: OnceLock<i32> = OnceLock::new();
    let result = *REGISTRATION_RESULT.get_or_init(|| unsafe {
        // sqlite-vec is linked into the executable by the Rust crate. The
        // official binding exposes its extension entry point for SQLite's
        // process-wide auto-extension registry.
        rusqlite::ffi::sqlite3_auto_extension(Some(std::mem::transmute::<
            *const (),
            unsafe extern "C" fn(
                *mut rusqlite::ffi::sqlite3,
                *mut *mut std::ffi::c_char,
                *const rusqlite::ffi::sqlite3_api_routines,
            ) -> std::ffi::c_int,
        >(
            sqlite_vec::sqlite3_vec_init as *const ()
        )))
    });
    if result != rusqlite::ffi::SQLITE_OK {
        return Err(StoreError::SqliteVecRegistration(result));
    }
    Ok(())
}

fn verify_sqlite_vec(connection: &Connection) -> Result<(), StoreError> {
    connection.query_row("SELECT vec_version()", [], |row| row.get::<_, String>(0))?;
    Ok(())
}

fn upsert_knowledge_plan(
    connection: &Connection,
    plan_json: &str,
    updated_at: &str,
) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO knowledge_plans (plan_key, plan_json, updated_at)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(plan_key) DO UPDATE SET
             plan_json = excluded.plan_json,
             updated_at = excluded.updated_at",
        params![DEFAULT_PLAN_KEY, plan_json, updated_at],
    )?;
    Ok(())
}

fn validate_plan_references(
    connection: &Connection,
    plan: &KnowledgePlan,
) -> Result<(), StoreError> {
    let mut referenced_ids = Vec::new();
    collect_plan_record_ids(&plan.roots, &mut referenced_ids);
    if referenced_ids.is_empty() {
        return Ok(());
    }

    const LOOKUP_CHUNK_SIZE: usize = 400;
    let referenced_ids = referenced_ids
        .into_iter()
        .map(|id| id.to_string())
        .collect::<Vec<_>>();
    let mut stored_ids = HashSet::with_capacity(referenced_ids.len());
    for chunk in referenced_ids.chunks(LOOKUP_CHUNK_SIZE) {
        let placeholders = sql_placeholders(chunk.len());
        let sql = format!(
            "SELECT id FROM notes WHERE id IN ({placeholders})
             UNION ALL
             SELECT id FROM knowledge_records WHERE id IN ({placeholders})"
        );
        let mut statement = connection.prepare(&sql)?;
        let rows = statement.query_map(
            rusqlite::params_from_iter(chunk.iter().chain(chunk.iter())),
            |row| row.get::<_, String>(0),
        )?;
        stored_ids.extend(rows.collect::<Result<Vec<_>, _>>()?);
    }
    if let Some(missing) = referenced_ids
        .into_iter()
        .find(|id| !stored_ids.contains(id))
    {
        return Err(StoreError::DanglingRecordReference(
            Uuid::parse_str(&missing).map_err(|error| conversion_error(0, error))?,
        ));
    }
    Ok(())
}

fn validate_all_knowledge_records_referenced(
    connection: &Connection,
    plan: &KnowledgePlan,
) -> Result<(), StoreError> {
    let mut referenced_ids = Vec::new();
    collect_plan_record_ids(&plan.roots, &mut referenced_ids);
    let referenced_ids = referenced_ids.into_iter().collect::<HashSet<_>>();
    let mut statement = connection.prepare("SELECT id FROM knowledge_records")?;
    let rows = statement.query_map([], |row| {
        let id: String = row.get(0)?;
        parse_uuid(id, 0)
    })?;
    for record_id in rows {
        let record_id = record_id?;
        if !referenced_ids.contains(&record_id) {
            return Err(StoreError::OrphanedKnowledgeRecord(record_id));
        }
    }
    Ok(())
}

fn collect_plan_record_ids(nodes: &[shiyong_domain::KnowledgeNode], output: &mut Vec<Uuid>) {
    for node in nodes {
        output.extend(node.record_ids.iter().copied());
        collect_plan_record_ids(&node.children, output);
    }
}

fn query_note(connection: &Connection, id: Uuid) -> Result<Note, StoreError> {
    connection
        .query_row(
            "SELECT id, original_text, purpose, ai_summary, ai_tags, ai_status,
                    source_app, source_title, source_url, created_at, updated_at,
                    placement_json, ai_error_code, ai_error_stage, content_text, content_json
             FROM notes WHERE id = ?1",
            params![id.to_string()],
            row_to_note,
        )
        .map_err(StoreError::from)
}

fn validate_embedding_model(model: &str) -> Result<(), StoreError> {
    if model.trim().is_empty() {
        return Err(StoreError::InvalidEmbedding(
            "embedding model must not be blank",
        ));
    }
    if model != model.trim() || model.chars().count() > MAX_EMBEDDING_MODEL_CHARS {
        return Err(StoreError::InvalidEmbedding(
            "embedding model must be trimmed and contain at most 200 characters",
        ));
    }
    Ok(())
}

fn validate_fragments(fragments: &[EmbeddingFragment]) -> Result<(), StoreError> {
    let mut fragment_ids = HashSet::new();
    let mut dimensions = None;
    for fragment in fragments {
        if fragment.fragment_id.trim().is_empty()
            || fragment.fragment_id != fragment.fragment_id.trim()
            || fragment.fragment_id.chars().count() > MAX_FRAGMENT_ID_CHARS
        {
            return Err(StoreError::InvalidEmbedding(
                "fragment id must be trimmed, non-empty, and contain at most 200 characters",
            ));
        }
        if !fragment_ids.insert(fragment.fragment_id.as_str()) {
            return Err(StoreError::InvalidEmbedding(
                "fragment ids must be unique within a note/model batch",
            ));
        }
        if fragment.text.trim().is_empty()
            || fragment.text.chars().count() > MAX_FRAGMENT_TEXT_CHARS
        {
            return Err(StoreError::InvalidEmbedding(
                "fragment text must be non-empty and contain at most 100000 characters",
            ));
        }
        validate_vector(&fragment.vector)?;
        match dimensions {
            Some(expected) if expected != fragment.vector.len() => {
                return Err(StoreError::InvalidEmbedding(
                    "all fragments in a note/model batch must have the same dimensions",
                ));
            }
            None => dimensions = Some(fragment.vector.len()),
            _ => {}
        }
    }
    Ok(())
}

fn validate_vector(vector: &[f32]) -> Result<(), StoreError> {
    if vector.is_empty() || vector.len() > MAX_EMBEDDING_DIMENSIONS {
        return Err(StoreError::InvalidEmbedding(
            "embedding dimensions must be between 1 and 65536",
        ));
    }
    if vector.iter().any(|value| !value.is_finite()) {
        return Err(StoreError::InvalidEmbedding(
            "embedding values must all be finite",
        ));
    }
    if vector.iter().all(|value| *value == 0.0) {
        return Err(StoreError::InvalidEmbedding(
            "embedding vector must have a non-zero norm",
        ));
    }
    Ok(())
}

fn encode_f32(vector: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(std::mem::size_of_val(vector));
    for value in vector {
        bytes.extend_from_slice(&value.to_ne_bytes());
    }
    bytes
}

fn insert_note_row(
    transaction: &Transaction<'_>,
    note: &Note,
    content_user_edited: bool,
) -> Result<(), StoreError> {
    let ai_tags = serde_json::to_string(&note.ai_tags)?;
    let content_json = note
        .content_document
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    transaction.execute(
        "INSERT INTO notes (
            id, original_text, content_text, content_json, purpose, ai_summary, ai_tags, ai_status,
            source_app, source_title, source_url, created_at, updated_at,
            ai_error_code, ai_error_stage, content_user_edited
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            note.id.to_string(),
            &note.original_text,
            &note.content_text,
            content_json,
            &note.purpose,
            &note.ai_summary,
            ai_tags,
            note.ai_status.as_str(),
            &note.source.app,
            &note.source.title,
            &note.source.url,
            note.created_at.to_rfc3339(),
            note.updated_at.to_rfc3339(),
            &note.ai_error_code,
            &note.ai_error_stage,
            content_user_edited,
        ],
    )?;
    Ok(())
}

fn attach_asset_rows(
    transaction: &Transaction<'_>,
    note_id: Uuid,
    asset_ids: &[Uuid],
    role: &str,
) -> Result<(), StoreError> {
    let note_id = note_id.to_string();
    let mut display_order: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(display_order) + 1, 0) FROM note_assets WHERE note_id = ?1",
        params![&note_id],
        |row| row.get(0),
    )?;
    let mut seen = HashSet::new();
    for asset_id in asset_ids {
        if !seen.insert(*asset_id) {
            continue;
        }
        let asset_id = asset_id.to_string();
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM assets WHERE id = ?1)",
            params![&asset_id],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(StoreError::InvalidAsset("asset does not exist"));
        }
        let changed = transaction.execute(
            "INSERT INTO note_assets (note_id, asset_id, role, display_order)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(note_id, asset_id) DO NOTHING",
            params![&note_id, &asset_id, role, display_order],
        )?;
        if changed > 0 {
            display_order += 1;
        }
    }
    Ok(())
}

fn search_like(
    connection: &Connection,
    query: &str,
    limit: usize,
) -> Result<Vec<NoteSummary>, StoreError> {
    let escaped = escape_like(query);
    let pattern = format!("%{escaped}%");
    let mut statement = connection.prepare(
        "SELECT id, substr(COALESCE(
                    NULLIF(content_text, ''), NULLIF(original_text, ''),
                    (SELECT a.original_name
                     FROM note_assets na JOIN assets a ON a.id = na.asset_id
                     WHERE na.note_id = notes.id
                     ORDER BY na.display_order LIMIT 1), ''
                ), 1, 180), purpose, ai_status,
                source_app, created_at, updated_at
         FROM notes
         WHERE content_text LIKE ?1 ESCAPE '\\'
            OR original_text LIKE ?1 ESCAPE '\\'
            OR purpose LIKE ?1 ESCAPE '\\'
            OR COALESCE(ai_summary, '') LIKE ?1 ESCAPE '\\'
            OR ai_tags LIKE ?1 ESCAPE '\\'
            OR EXISTS (
                SELECT 1
                FROM note_assets na JOIN assets a ON a.id = na.asset_id
                WHERE na.note_id = notes.id
                  AND a.original_name LIKE ?1 ESCAPE '\\'
            )
            OR EXISTS (
                SELECT 1 FROM knowledge_records r
                WHERE r.source_note_id = notes.id
                  AND (
                    r.title LIKE ?1 ESCAPE '\\'
                    OR r.content LIKE ?1 ESCAPE '\\'
                    OR r.tags_json LIKE ?1 ESCAPE '\\'
                    OR r.fields_json LIKE ?1 ESCAPE '\\'
                  )
            )
         ORDER BY CASE WHEN purpose LIKE ?1 ESCAPE '\\' THEN 0 ELSE 1 END,
                  created_at DESC
         LIMIT ?2",
    )?;
    collect_summaries(&mut statement, params![pattern, limit])
}

fn collect_summaries<P: rusqlite::Params>(
    statement: &mut rusqlite::Statement<'_>,
    params: P,
) -> Result<Vec<NoteSummary>, StoreError> {
    let rows = statement.query_map(params, row_to_summary)?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::from)
}

fn row_to_summary(row: &rusqlite::Row<'_>) -> rusqlite::Result<NoteSummary> {
    let id: String = row.get(0)?;
    let ai_status: String = row.get(3)?;
    let created_at: String = row.get(5)?;
    let updated_at: String = row.get(6)?;

    Ok(NoteSummary {
        id: parse_uuid(id, 0)?,
        original_preview: row.get(1)?,
        purpose: row.get(2)?,
        ai_status: parse_ai_status(ai_status, 3)?,
        source_app: row.get(4)?,
        created_at: parse_datetime(created_at, 5)?,
        updated_at: parse_datetime(updated_at, 6)?,
    })
}

fn row_to_note(row: &rusqlite::Row<'_>) -> rusqlite::Result<Note> {
    let id: String = row.get(0)?;
    let ai_tags: String = row.get(4)?;
    let ai_status: String = row.get(5)?;
    let created_at: String = row.get(9)?;
    let updated_at: String = row.get(10)?;
    let placement_json: Option<String> = row.get(11)?;
    let content_json: Option<String> = row.get(15)?;

    Ok(Note {
        id: parse_uuid(id, 0)?,
        original_text: row.get(1)?,
        content_text: row.get(14)?,
        content_document: content_json
            .map(|value| {
                serde_json::from_str::<ContentDocument>(&value)
                    .map_err(|error| conversion_error(15, error))
            })
            .transpose()?,
        purpose: row.get(2)?,
        ai_summary: row.get(3)?,
        ai_tags: parse_tags(ai_tags, 4)?,
        ai_status: parse_ai_status(ai_status, 5)?,
        ai_error_code: row.get(12)?,
        ai_error_stage: row.get(13)?,
        placement: placement_json
            .map(|value| {
                serde_json::from_str::<NotePlacement>(&value)
                    .map_err(|error| conversion_error(11, error))
            })
            .transpose()?,
        source: NoteSource {
            app: row.get(6)?,
            title: row.get(7)?,
            url: row.get(8)?,
        },
        created_at: parse_datetime(created_at, 9)?,
        updated_at: parse_datetime(updated_at, 10)?,
    })
}

fn row_to_asset(row: &rusqlite::Row<'_>) -> rusqlite::Result<Asset> {
    let id: String = row.get(0)?;
    let media_kind: String = row.get(4)?;
    let byte_length: i64 = row.get(5)?;
    let created_at: String = row.get(7)?;
    Ok(Asset {
        id: parse_uuid(id, 0)?,
        sha256: row.get(1)?,
        original_name: row.get(2)?,
        mime_type: row.get(3)?,
        kind: parse_asset_kind(&media_kind).map_err(|error| conversion_error(4, error))?,
        byte_length: u64::try_from(byte_length).map_err(|error| conversion_error(5, error))?,
        object_path: row.get(6)?,
        created_at: parse_datetime(created_at, 7)?,
    })
}

fn asset_kind_label(kind: &AssetKind) -> &'static str {
    match kind {
        AssetKind::Image => "image",
        AssetKind::Document => "document",
        AssetKind::File => "file",
    }
}

fn parse_asset_kind(value: &str) -> Result<AssetKind, InvalidAssetKind> {
    match value {
        "image" => Ok(AssetKind::Image),
        "document" => Ok(AssetKind::Document),
        "file" => Ok(AssetKind::File),
        _ => Err(InvalidAssetKind),
    }
}

#[derive(Debug)]
struct InvalidAssetKind;

impl std::fmt::Display for InvalidAssetKind {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("invalid stored asset kind")
    }
}

impl std::error::Error for InvalidAssetKind {}

fn classify_asset(file_name: &str) -> (AssetKind, String) {
    let extension = Path::new(file_name)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let (kind, mime_type) = match extension.as_str() {
        "png" => (AssetKind::Image, "image/png"),
        "jpg" | "jpeg" => (AssetKind::Image, "image/jpeg"),
        "gif" => (AssetKind::Image, "image/gif"),
        "webp" => (AssetKind::Image, "image/webp"),
        "bmp" => (AssetKind::Image, "image/bmp"),
        "tif" | "tiff" => (AssetKind::Image, "image/tiff"),
        "pdf" => (AssetKind::Document, "application/pdf"),
        "doc" => (AssetKind::Document, "application/msword"),
        "docx" => (
            AssetKind::Document,
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        ),
        "xls" => (AssetKind::Document, "application/vnd.ms-excel"),
        "xlsx" | "xlsm" => (
            AssetKind::Document,
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        ),
        "ppt" => (AssetKind::Document, "application/vnd.ms-powerpoint"),
        "pptx" => (
            AssetKind::Document,
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        ),
        "txt" => (AssetKind::Document, "text/plain"),
        "md" => (AssetKind::Document, "text/markdown"),
        "csv" => (AssetKind::Document, "text/csv"),
        "json" => (AssetKind::Document, "application/json"),
        "html" | "htm" => (AssetKind::Document, "text/html"),
        "rtf" => (AssetKind::Document, "application/rtf"),
        "odt" => (
            AssetKind::Document,
            "application/vnd.oasis.opendocument.text",
        ),
        "ods" => (
            AssetKind::Document,
            "application/vnd.oasis.opendocument.spreadsheet",
        ),
        "odp" => (
            AssetKind::Document,
            "application/vnd.oasis.opendocument.presentation",
        ),
        _ => (AssetKind::File, "application/octet-stream"),
    };
    (kind, mime_type.to_owned())
}

fn row_to_knowledge_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<StructuredKnowledgeRecord> {
    let id: String = row.get(0)?;
    let source_note_id: String = row.get(1)?;
    let fields_json: String = row.get(5)?;
    let tags_json: String = row.get(6)?;
    let placement_json: String = row.get(7)?;
    Ok(StructuredKnowledgeRecord {
        id: parse_uuid(id, 0)?,
        source_note_id: parse_uuid(source_note_id, 1)?,
        title: row.get(2)?,
        content: row.get(3)?,
        record_type: row.get(4)?,
        fields: serde_json::from_str(&fields_json).map_err(|error| conversion_error(5, error))?,
        tags: serde_json::from_str(&tags_json).map_err(|error| conversion_error(6, error))?,
        placement: serde_json::from_str(&placement_json)
            .map_err(|error| conversion_error(7, error))?,
    })
}

fn parse_uuid(value: String, column: usize) -> rusqlite::Result<Uuid> {
    Uuid::parse_str(&value).map_err(|error| conversion_error(column, error))
}

fn parse_tags(value: String, column: usize) -> rusqlite::Result<Vec<String>> {
    serde_json::from_str(&value).map_err(|error| conversion_error(column, error))
}

fn parse_ai_status(value: String, column: usize) -> rusqlite::Result<AiStatus> {
    AiStatus::try_from(value.as_str()).map_err(|error| conversion_error(column, error))
}

fn parse_datetime(value: String, column: usize) -> rusqlite::Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(&value)
        .map(|value| value.with_timezone(&Utc))
        .map_err(|error| conversion_error(column, error))
}

fn conversion_error(
    column: usize,
    error: impl std::error::Error + Send + Sync + 'static,
) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, Box::new(error))
}

fn quote_fts(query: &str) -> String {
    format!("\"{}\"", query.replace('"', "\"\""))
}

fn sql_placeholders(count: usize) -> String {
    std::iter::repeat_n("?", count)
        .collect::<Vec<_>>()
        .join(",")
}

fn escape_like(query: &str) -> String {
    query
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn normalize_limit(limit: Option<usize>) -> usize {
    limit.unwrap_or(DEFAULT_LIMIT).clamp(1, 500)
}

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("invalid note: {0}")]
    Domain(#[from] DomainError),
    #[error("invalid stored JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("asset I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("invalid asset: {0}")]
    InvalidAsset(&'static str),
    #[error("database lock is unavailable")]
    Poisoned,
    #[error("note {0} was not found")]
    NotFound(Uuid),
    #[error("knowledge plan references missing note {0}")]
    DanglingRecordReference(Uuid),
    #[error("structured knowledge record {0} is not reachable from the knowledge plan")]
    OrphanedKnowledgeRecord(Uuid),
    #[error("sqlite-vec auto-extension registration failed with SQLite code {0}")]
    SqliteVecRegistration(i32),
    #[error("invalid embedding: {0}")]
    InvalidEmbedding(&'static str),
    #[error("database migration integrity check failed: {0}")]
    MigrationIntegrity(&'static str),
    #[error("database schema version {found} is newer than supported version {supported}")]
    UnsupportedSchemaVersion { found: i64, supported: i64 },
}

#[cfg(test)]
mod tests {
    use super::*;
    use shiyong_domain::{
        AI_SETTINGS_SCHEMA_VERSION, AiProviderSettings, AiRequestSettings,
        EmbeddingProviderSettings, GeneralSettings, KnowledgeNode, RetrievalSettings,
        ThemePreference,
    };
    use tempfile::tempdir;

    fn input(original_text: &str, purpose: &str) -> CreateNoteInput {
        CreateNoteInput {
            original_text: original_text.into(),
            content_text: None,
            content_document: None,
            purpose: purpose.into(),
            source_app: Some("Excel".into()),
            source_title: None,
            source_url: None,
        }
    }

    fn planning_result(note_id: Uuid, content_text: &str) -> AiPlanningResult {
        let node_id = Uuid::new_v4();
        AiPlanningResult {
            summary: "AI summary".into(),
            tags: vec!["AI".into()],
            content_text: Some(content_text.into()),
            content_document: Some(ContentDocument {
                schema_version: shiyong_domain::CONTENT_DOCUMENT_SCHEMA_VERSION,
                engine: "shiyong_blocks".into(),
                document: serde_json::json!({
                    "blocks": [{"type": "paragraph", "text": content_text}]
                }),
            }),
            placement: NotePlacement {
                path: vec![node_id],
                node_id,
                reason: None,
            },
            plan: KnowledgePlan {
                schema_version: shiyong_domain::KNOWLEDGE_PLAN_SCHEMA_VERSION,
                roots: vec![KnowledgeNode {
                    id: node_id,
                    title: "AI classification".into(),
                    description: None,
                    record_ids: vec![note_id],
                    children: Vec::new(),
                }],
            },
        }
    }

    #[test]
    fn persists_and_reopens_notes() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("notes.db");
        let id = {
            let store = NoteStore::open(&path).unwrap();
            store
                .create(input("=SUM(B2:B12)", "汇总本月销售额"))
                .unwrap()
                .id
        };

        let reopened = NoteStore::open(&path).unwrap();
        let note = reopened.get(id).unwrap().unwrap();
        assert_eq!(note.original_text, "=SUM(B2:B12)");
        assert_eq!(note.purpose, "汇总本月销售额");
        assert_eq!(note.ai_status, AiStatus::NotConfigured);
    }

    #[test]
    fn searches_chinese_purpose_with_trigram_index() {
        let store = NoteStore::in_memory().unwrap();
        store
            .create(input("SELECT sum(amount) FROM orders", "查询季度销售总额"))
            .unwrap();
        store
            .create(input(
                "=XLOOKUP(A2, Sheet2!A:A, Sheet2!D:D)",
                "补全客户行业",
            ))
            .unwrap();

        let results = store.search("季度销售", None).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].purpose, "查询季度销售总额");
    }

    #[test]
    fn falls_back_to_like_for_short_queries_and_escapes_wildcards() {
        let store = NoteStore::in_memory().unwrap();
        store.create(input("利润率 18%", "复盘")).unwrap();

        assert_eq!(store.search("复盘", None).unwrap().len(), 1);
        assert_eq!(store.search("18%", None).unwrap().len(), 1);
        assert!(store.search("18_", None).unwrap().is_empty());
    }

    #[test]
    fn returns_newest_notes_first() {
        let store = NoteStore::in_memory().unwrap();
        let first = store.create(input("first", "one")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let second = store.create(input("second", "two")).unwrap();

        let notes = store.list(None).unwrap();
        assert_eq!(notes[0].id, second.id);
        assert_eq!(notes[1].id, first.id);
    }

    #[test]
    fn records_the_current_schema_version() {
        let store = NoteStore::in_memory().unwrap();
        let connection = store.connection.lock().unwrap();
        let version: i64 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();

        assert_eq!(version, SCHEMA_VERSION);
    }

    #[test]
    fn migrates_legacy_v7_asset_uniqueness_without_losing_links() {
        let directory = tempdir().unwrap();
        let database = directory.path().join("legacy-v7.db");
        let object_root = directory.path().join("data");
        let import_temp = directory.path().join("temp");
        let source = directory.path().join("renamed-policy.pdf");
        let bytes = b"same-object-different-source-name";
        fs::write(&source, bytes).unwrap();
        let sha256 = format!("{:x}", Sha256::digest(bytes));
        let relative_object = PathBuf::from("objects")
            .join("sha256")
            .join(&sha256[..2])
            .join(&sha256);
        let object_path = object_root.join(&relative_object);
        fs::create_dir_all(object_path.parent().unwrap()).unwrap();
        fs::write(&object_path, bytes).unwrap();
        let note_id = Uuid::new_v4();
        let asset_id = Uuid::new_v4();
        let now = Utc::now().to_rfc3339();

        {
            let mut connection = Connection::open(&database).unwrap();
            migrate_to_v1(&mut connection).unwrap();
            migrate_to_v2(&mut connection).unwrap();
            migrate_to_v3(&mut connection).unwrap();
            migrate_to_v4(&mut connection).unwrap();
            migrate_to_v5(&mut connection).unwrap();
            migrate_to_v6(&mut connection).unwrap();
            migrate_to_v7(&mut connection).unwrap();
            connection
                .execute(
                    "INSERT INTO notes (
                        id, original_text, purpose, ai_summary, ai_tags, ai_status,
                        source_app, source_title, source_url, created_at, updated_at
                     ) VALUES (?1, '', 'legacy attachment', NULL, '[]', 'not_configured',
                               NULL, NULL, NULL, ?2, ?2)",
                    params![note_id.to_string(), &now],
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO assets (
                        id, sha256, original_name, mime_type, media_kind,
                        byte_length, object_path, created_at
                     ) VALUES (?1, ?2, 'policy.pdf', 'application/pdf', 'document',
                               ?3, ?4, ?5)",
                    params![
                        asset_id.to_string(),
                        &sha256,
                        bytes.len() as u64,
                        relative_object.to_string_lossy().replace('\\', "/"),
                        &now,
                    ],
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO note_assets (note_id, asset_id, role, display_order)
                     VALUES (?1, ?2, 'source', 0)",
                    params![note_id.to_string(), asset_id.to_string()],
                )
                .unwrap();

            connection
                .pragma_update(None, "foreign_keys", "OFF")
                .unwrap();
            let transaction = connection.transaction().unwrap();
            transaction
                .execute_batch(
                    "CREATE TABLE assets_legacy (
                        id TEXT PRIMARY KEY NOT NULL,
                        sha256 TEXT NOT NULL UNIQUE,
                        original_name TEXT NOT NULL,
                        mime_type TEXT NOT NULL,
                        media_kind TEXT NOT NULL,
                        byte_length INTEGER NOT NULL,
                        object_path TEXT NOT NULL,
                        created_at TEXT NOT NULL
                     );
                     INSERT INTO assets_legacy SELECT * FROM assets;
                     DROP TABLE assets;
                     ALTER TABLE assets_legacy RENAME TO assets;",
                )
                .unwrap();
            transaction.pragma_update(None, "user_version", 7).unwrap();
            transaction.commit().unwrap();
            connection
                .pragma_update(None, "foreign_keys", "ON")
                .unwrap();
        }

        let store = NoteStore::open(&database).unwrap();
        let linked = store.list_assets(note_id).unwrap();
        assert_eq!(linked.len(), 1);
        assert_eq!(linked[0].id, asset_id);
        let renamed = store
            .import_asset(&source, &object_root, &import_temp)
            .unwrap();
        assert_ne!(renamed.id, asset_id);
        assert_eq!(renamed.sha256, sha256);
        assert_eq!(renamed.original_name, "renamed-policy.pdf");
    }

    #[test]
    fn imports_deduplicates_and_searches_asset_only_notes() {
        let directory = tempdir().unwrap();
        let database = directory.path().join("notes.db");
        let source = directory.path().join("quarterly-report.png");
        let object_root = directory.path().join("data");
        let import_temp = directory.path().join("temp");
        fs::write(&source, b"not-real-image-but-stable-test-bytes").unwrap();
        let store = NoteStore::open(database).unwrap();

        let first = store
            .import_asset(&source, &object_root, &import_temp)
            .unwrap();
        let duplicate = store
            .import_asset(&source, &object_root, &import_temp)
            .unwrap();
        assert_eq!(first.id, duplicate.id);
        assert_eq!(first.kind, AssetKind::Image);
        assert!(object_root.join(&first.object_path).is_file());
        let renamed_source = directory.path().join("renamed-report.png");
        fs::copy(&source, &renamed_source).unwrap();
        let renamed = store
            .import_asset(&renamed_source, &object_root, &import_temp)
            .unwrap();
        assert_ne!(first.id, renamed.id);
        assert_eq!(first.sha256, renamed.sha256);
        assert_eq!(first.object_path, renamed.object_path);
        assert_eq!(renamed.original_name, "renamed-report.png");

        let note = store
            .create_asset_note(CreateAssetNoteInput {
                asset_ids: vec![first.id],
                purpose: "季度材料归档".into(),
                source_app: None,
                source_title: None,
                source_url: None,
            })
            .unwrap();
        assert!(note.original_text.is_empty());
        assert_eq!(store.list_assets(note.id).unwrap(), vec![first.clone()]);

        let text_note = store
            .create(input(
                "quarterly-report appears in ordinary text",
                "文本命中",
            ))
            .unwrap();
        let results = store.search("quarterly-report", None).unwrap();
        assert_eq!(results.len(), 2);
        assert!(results.iter().any(|result| result.id == text_note.id));
        let asset_result = results.iter().find(|result| result.id == note.id).unwrap();
        assert_eq!(asset_result.original_preview, first.original_name);
    }

    #[test]
    fn text_and_assets_are_linked_in_one_transaction() {
        let directory = tempdir().unwrap();
        let source = directory.path().join("source.pdf");
        fs::write(&source, b"pdf-test").unwrap();
        let store = NoteStore::open(directory.path().join("notes.db")).unwrap();
        let asset = store
            .import_asset(
                &source,
                directory.path().join("data"),
                directory.path().join("temp"),
            )
            .unwrap();

        let note = store
            .create_with_assets(input("  exact source\r\n", "合同依据"), &[asset.id])
            .unwrap();
        assert_eq!(note.original_text, "  exact source\r\n");
        assert_eq!(store.list_assets(note.id).unwrap(), vec![asset]);
        let without_asset = store
            .update_with_assets(
                note.id,
                UpdateNoteWithAssetsInput {
                    content_text: "保留文字，移除附件".into(),
                    content_document: None,
                    purpose: "合同依据".into(),
                    asset_ids: Vec::new(),
                },
            )
            .unwrap();
        assert_eq!(without_asset.original_text, "  exact source\r\n");
        assert!(store.list_assets(note.id).unwrap().is_empty());

        let missing = Uuid::new_v4();
        assert!(matches!(
            store.create_with_assets(input("rollback", "should not persist"), &[missing]),
            Err(StoreError::InvalidAsset("asset does not exist"))
        ));
        assert!(store.search("should not persist", None).unwrap().is_empty());
    }

    #[test]
    fn updates_asset_only_note_and_attachment_set_atomically() {
        let directory = tempdir().unwrap();
        let source = directory.path().join("policy.pdf");
        fs::write(&source, b"policy-pdf").unwrap();
        let store = NoteStore::open(directory.path().join("notes.db")).unwrap();
        let asset = store
            .import_asset(
                &source,
                directory.path().join("data"),
                directory.path().join("temp"),
            )
            .unwrap();
        let note = store
            .create_asset_note(CreateAssetNoteInput {
                asset_ids: vec![asset.id],
                purpose: "旧用途".into(),
                source_app: None,
                source_title: None,
                source_url: None,
            })
            .unwrap();

        let updated = store
            .update_with_assets(
                note.id,
                UpdateNoteWithAssetsInput {
                    content_text: String::new(),
                    content_document: None,
                    purpose: "新用途".into(),
                    asset_ids: vec![asset.id],
                },
            )
            .unwrap();
        assert!(updated.original_text.is_empty());
        assert!(updated.content_text.is_empty());
        assert_eq!(updated.purpose, "新用途");
        assert_eq!(store.list_assets(note.id).unwrap(), vec![asset]);

        assert!(
            store
                .update_with_assets(
                    note.id,
                    UpdateNoteWithAssetsInput {
                        content_text: String::new(),
                        content_document: None,
                        purpose: "不应保存".into(),
                        asset_ids: vec![Uuid::new_v4()],
                    },
                )
                .is_err()
        );
        assert_eq!(store.get(note.id).unwrap().unwrap().purpose, "新用途");
    }

    #[test]
    fn purges_only_unreferenced_asset_objects() {
        let directory = tempdir().unwrap();
        let object_root = directory.path().join("data");
        let import_temp = directory.path().join("temp");
        let linked_source = directory.path().join("linked.pdf");
        let linked_alias_source = directory.path().join("linked-alias.pdf");
        let orphan_source = directory.path().join("orphan.pdf");
        fs::write(&linked_source, b"linked-bytes").unwrap();
        fs::write(&linked_alias_source, b"linked-bytes").unwrap();
        fs::write(&orphan_source, b"orphan-bytes").unwrap();
        let store = NoteStore::open(directory.path().join("notes.db")).unwrap();
        let linked = store
            .import_asset(&linked_source, &object_root, &import_temp)
            .unwrap();
        let orphan = store
            .import_asset(&orphan_source, &object_root, &import_temp)
            .unwrap();
        let linked_alias = store
            .import_asset(&linked_alias_source, &object_root, &import_temp)
            .unwrap();
        store
            .create_asset_note(CreateAssetNoteInput {
                asset_ids: vec![linked.id],
                purpose: "保留".into(),
                source_app: None,
                source_title: None,
                source_url: None,
            })
            .unwrap();

        let purged = store
            .purge_orphan_assets(&object_root, Utc::now() + chrono::Duration::seconds(1))
            .unwrap();
        assert_eq!(purged, 2);
        assert!(object_root.join(linked.object_path).is_file());
        assert!(!object_root.join(orphan.object_path).exists());
        assert!(store.get_asset(linked.id).unwrap().is_some());
        assert!(store.get_asset(linked_alias.id).unwrap().is_none());
        assert!(store.get_asset(orphan.id).unwrap().is_none());
    }

    #[test]
    fn updates_content_without_rewriting_the_original() {
        let store = NoteStore::in_memory().unwrap();
        let note = store.create(input("before", "old purpose")).unwrap();
        let updated = store
            .update(
                note.id,
                UpdateNoteInput {
                    content_text: "  SELECT 1;\n".into(),
                    content_document: None,
                    purpose: "  new purpose  ".into(),
                },
            )
            .unwrap();

        assert_eq!(updated.original_text, "before");
        assert_eq!(updated.content_text, "  SELECT 1;\n");
        assert_eq!(updated.purpose, "new purpose");
        assert_eq!(updated.ai_status, AiStatus::NotConfigured);
    }

    #[test]
    fn checkpoint_preserves_original_and_blocks_late_ai_content_overwrite() {
        let store = NoteStore::in_memory().unwrap();
        let note = store
            .create(input("  exact captured source\r\n", "initial purpose"))
            .unwrap();
        let document = ContentDocument {
            schema_version: shiyong_domain::CONTENT_DOCUMENT_SCHEMA_VERSION,
            engine: "shiyong_blocks".into(),
            document: serde_json::json!({
                "blocks": [{"type": "paragraph", "text": "reviewed working copy"}]
            }),
        };

        let checkpointed = store
            .checkpoint(
                note.id,
                CheckpointNoteInput {
                    content_text: "reviewed working copy".into(),
                    content_document: Some(document.clone()),
                    purpose: "reviewed purpose".into(),
                },
            )
            .unwrap();
        assert_eq!(checkpointed.original_text, "  exact captured source\r\n");

        let completed = store
            .apply_ai_planning(note.id, planning_result(note.id, "late AI rewrite"))
            .unwrap();
        assert_eq!(completed.original_text, "  exact captured source\r\n");
        assert_eq!(completed.content_text, "reviewed working copy");
        assert_eq!(completed.content_document, Some(document));
        assert_eq!(completed.ai_status, AiStatus::Completed);
    }

    #[test]
    fn explicit_content_on_create_is_not_replaced_by_ai_planning() {
        let store = NoteStore::in_memory().unwrap();
        let document = ContentDocument {
            schema_version: shiyong_domain::CONTENT_DOCUMENT_SCHEMA_VERSION,
            engine: "shiyong_blocks".into(),
            document: serde_json::json!({
                "blocks": [{"type": "paragraph", "text": "explicit local content"}]
            }),
        };
        let note = store
            .create(CreateNoteInput {
                original_text: "captured source".into(),
                content_text: Some("explicit local content".into()),
                content_document: Some(document.clone()),
                purpose: "purpose".into(),
                source_app: None,
                source_title: None,
                source_url: None,
            })
            .unwrap();

        let completed = store
            .apply_ai_planning(note.id, planning_result(note.id, "AI replacement"))
            .unwrap();
        assert_eq!(completed.content_text, "explicit local content");
        assert_eq!(completed.content_document, Some(document));
    }

    #[test]
    fn migrates_v1_without_rewriting_existing_note_text() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("v1.db");
        let note_id = Uuid::new_v4();
        let original_text = "  SELECT * FROM orders;\r\n";
        {
            let mut connection = Connection::open(&path).unwrap();
            migrate_to_v1(&mut connection).unwrap();
            connection
                .execute(
                    "INSERT INTO notes (
                        id, original_text, purpose, ai_summary, ai_tags, ai_status,
                        source_app, source_title, source_url, created_at, updated_at
                     ) VALUES (?1, ?2, ?3, NULL, '[]', 'not_configured',
                               NULL, NULL, NULL, ?4, ?4)",
                    params![
                        note_id.to_string(),
                        original_text,
                        "旧数据",
                        Utc::now().to_rfc3339()
                    ],
                )
                .unwrap();
        }

        let store = NoteStore::open(&path).unwrap();
        let note = store.get(note_id).unwrap().unwrap();
        assert_eq!(note.original_text, original_text);
        assert!(note.placement.is_none());
        assert!(note.ai_error_code.is_none());
        assert!(note.ai_error_stage.is_none());
        let connection = store.connection.lock().unwrap();
        let version: i64 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
    }

    #[test]
    fn migrates_v2_failed_notes_with_empty_failure_metadata() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("v2.db");
        let note_id = Uuid::new_v4();
        let original_text = "  retained verbatim\r\n";
        {
            let mut connection = Connection::open(&path).unwrap();
            migrate_to_v1(&mut connection).unwrap();
            migrate_to_v2(&mut connection).unwrap();
            connection
                .execute(
                    "INSERT INTO notes (
                        id, original_text, purpose, ai_summary, ai_tags, ai_status,
                        source_app, source_title, source_url, created_at, updated_at,
                        placement_json
                     ) VALUES (?1, ?2, 'migration probe', NULL, '[]', 'failed',
                               NULL, NULL, NULL, ?3, ?3, NULL)",
                    params![note_id.to_string(), original_text, Utc::now().to_rfc3339()],
                )
                .unwrap();
        }

        let store = NoteStore::open(&path).unwrap();
        let note = store.get(note_id).unwrap().unwrap();
        assert_eq!(note.original_text, original_text);
        assert_eq!(note.ai_status, AiStatus::Failed);
        assert!(note.ai_error_code.is_none());
        assert!(note.ai_error_stage.is_none());
        let connection = store.connection.lock().unwrap();
        let version: i64 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
    }

    #[test]
    fn persists_safe_ai_failure_and_clears_it_when_retrying() {
        let store = NoteStore::in_memory().unwrap();
        let note = store.create(input("SELECT 1", "diagnostic probe")).unwrap();

        let failed = store
            .mark_ai_failed(note.id, "planning", "model_not_found")
            .unwrap();
        assert_eq!(failed.ai_status, AiStatus::Failed);
        assert_eq!(failed.ai_error_stage.as_deref(), Some("planning"));
        assert_eq!(failed.ai_error_code.as_deref(), Some("model_not_found"));

        let retrying = store.update_ai_status(note.id, AiStatus::Queued).unwrap();
        assert_eq!(retrying.ai_status, AiStatus::Queued);
        assert!(retrying.ai_error_stage.is_none());
        assert!(retrying.ai_error_code.is_none());
    }

    #[test]
    fn rejects_human_or_provider_messages_as_ai_failure_metadata() {
        let store = NoteStore::in_memory().unwrap();
        let note = store.create(input("SELECT 1", "diagnostic probe")).unwrap();

        let error = store
            .mark_ai_failed(note.id, "planning", "Model not found: secret detail")
            .unwrap_err();
        assert!(matches!(
            error,
            StoreError::Domain(DomainError::InvalidValue {
                field: "ai_error_code",
                ..
            })
        ));
        let unchanged = store.get(note.id).unwrap().unwrap();
        assert_eq!(unchanged.ai_status, AiStatus::NotConfigured);
        assert!(unchanged.ai_error_code.is_none());
        assert!(unchanged.ai_error_stage.is_none());
    }

    #[test]
    fn persists_non_secret_settings_separately_from_opaque_secret() {
        let store = NoteStore::in_memory().unwrap();
        let settings = ai_settings(3);
        let secret = [0_u8, 255, 17, 99];
        let embedding_secret = [7_u8, 8, 9];

        store.save_ai_settings(&settings).unwrap();
        store.save_ai_secret(&secret).unwrap();
        store.save_embedding_secret(&embedding_secret).unwrap();

        assert_eq!(store.get_ai_settings().unwrap(), Some(settings));
        assert_eq!(store.get_ai_secret().unwrap().as_deref(), Some(&secret[..]));
        assert_eq!(
            store.get_embedding_secret().unwrap().as_deref(),
            Some(&embedding_secret[..])
        );
        let connection = store.connection.lock().unwrap();
        let settings_has_secret: bool = connection
            .query_row(
                "SELECT secret_blob IS NOT NULL FROM app_settings WHERE setting_key = ?1",
                params![AI_SETTINGS_KEY],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!settings_has_secret);
    }

    #[test]
    fn persists_general_settings_with_defaults_when_missing() {
        let store = NoteStore::in_memory().unwrap();
        assert_eq!(
            store.get_general_settings().unwrap(),
            GeneralSettings::default()
        );

        let settings = GeneralSettings {
            theme: ThemePreference::Dark,
            start_on_login: true,
            ..GeneralSettings::default()
        };
        store.save_general_settings(&settings).unwrap();

        assert_eq!(store.get_general_settings().unwrap(), settings);
    }

    #[test]
    fn atomically_applies_ai_fields_placement_and_recursive_plan() {
        let store = NoteStore::in_memory().unwrap();
        let note = store.create(input("=SUM(B2:B12)", "月报合计")).unwrap();
        let root_id = Uuid::new_v4();
        let target_id = Uuid::new_v4();
        let placement = NotePlacement {
            path: vec![root_id, target_id],
            node_id: target_id,
            reason: Some("复用现有月报标题".into()),
        };
        let plan = KnowledgePlan {
            schema_version: shiyong_domain::KNOWLEDGE_PLAN_SCHEMA_VERSION,
            roots: vec![KnowledgeNode {
                id: root_id,
                title: "Excel".into(),
                description: None,
                record_ids: Vec::new(),
                children: vec![KnowledgeNode {
                    id: target_id,
                    title: "月度销售".into(),
                    description: None,
                    record_ids: vec![note.id],
                    children: Vec::new(),
                }],
            }],
        };

        let updated = store
            .apply_ai_planning(
                note.id,
                AiPlanningResult {
                    summary: "计算月报销售额合计。".into(),
                    tags: vec!["Excel".into(), "月报".into()],
                    content_text: Some("月度销售额合计\n\n=SUM(B2:B12)".into()),
                    content_document: Some(ContentDocument {
                        schema_version: 1,
                        engine: "shiyong_blocks".into(),
                        document: serde_json::json!({
                            "blocks": [
                                {"type": "heading", "level": 2, "text": "月度销售额合计"},
                                {"type": "code", "language": "excel", "text": "=SUM(B2:B12)"}
                            ]
                        }),
                    }),
                    placement: placement.clone(),
                    plan: plan.clone(),
                },
            )
            .unwrap();

        assert_eq!(updated.original_text, "=SUM(B2:B12)");
        assert_eq!(updated.content_text, "月度销售额合计\n\n=SUM(B2:B12)");
        assert_eq!(
            updated
                .content_document
                .as_ref()
                .map(|value| value.engine.as_str()),
            Some("shiyong_blocks")
        );
        assert_eq!(updated.ai_status, AiStatus::Completed);
        assert_eq!(updated.placement, Some(placement));
        assert_eq!(store.get_knowledge_plan().unwrap(), Some(plan));
    }

    #[test]
    fn searches_f32_blob_embeddings_with_sqlite_vec_cosine_distance() {
        let store = NoteStore::in_memory().unwrap();
        let near = store.create(input("near", "near vector")).unwrap();
        let far = store.create(input("far", "far vector")).unwrap();
        store
            .save_embeddings(
                near.id,
                "test-embedding",
                &[EmbeddingFragment {
                    fragment_id: "original:0".into(),
                    text: "near fragment".into(),
                    vector: vec![1.0, 0.0, 0.0],
                }],
            )
            .unwrap();
        store
            .save_embeddings(
                far.id,
                "test-embedding",
                &[EmbeddingFragment {
                    fragment_id: "original:0".into(),
                    text: "far fragment".into(),
                    vector: vec![0.0, 1.0, 0.0],
                }],
            )
            .unwrap();

        let matches = store
            .search_embeddings("test-embedding", &[0.9, 0.1, 0.0], Some(1.0), Some(2))
            .unwrap();
        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0].note_id, near.id);
        assert!(matches[0].cosine_distance < matches[1].cosine_distance);
    }

    fn ai_settings(dimensions: usize) -> AiSettings {
        AiSettings {
            schema_version: AI_SETTINGS_SCHEMA_VERSION,
            enabled: true,
            privacy_mode: false,
            provider: AiProviderSettings {
                kind: "openai_compatible".into(),
                base_url: "https://example.invalid/v1".into(),
                chat_model: "chat-model".into(),
                embedding_model: None,
                embedding_dimensions: None,
            },
            embedding: Some(EmbeddingProviderSettings {
                kind: "openai_compatible".into(),
                base_url: "https://embedding.example.invalid/v1".into(),
                model: "embedding-model".into(),
                dimensions,
            }),
            request: AiRequestSettings::default(),
            retrieval: RetrievalSettings::default(),
        }
    }
}
