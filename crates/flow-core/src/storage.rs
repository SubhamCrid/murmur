use std::path::{Path, PathBuf};
use std::time::Duration;

use directories::ProjectDirs;
use os_bridge::PasteShortcut;
use rusqlite::{Connection, params};
use thiserror::Error;

use crate::config::{
    AppRule, AppSettings, DictionaryEntry, HistoryEntry, HistoryStats, NoteEntry, SnippetEntry,
    TonePreset,
};

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

pub struct Storage {
    conn: Connection,
}

impl Storage {
    pub fn default_db_path() -> PathBuf {
        if let Some(proj) = ProjectDirs::from("com", "Murmur", "Murmur") {
            return proj.data_local_dir().join("murmur.db");
        }
        PathBuf::from("murmur.db")
    }

    pub fn backup_db_before_upgrade(db_path: &Path, previous_version: &str) -> Result<Option<PathBuf>, StorageError> {
        if !db_path.is_file() {
            return Ok(None);
        }
        let db_name = db_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("murmur.db");
        let backup_path = db_path.with_file_name(format!("{db_name}.pre-v{previous_version}.bak"));
        if backup_path.is_file() {
            return Ok(Some(backup_path));
        }

        // Checkpoint any WAL pages into the main database file before snapshotting.
        if let Ok(conn) = Connection::open(db_path) {
            let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        }
        let tmp_path = backup_path.with_extension("bak.tmp");
        std::fs::copy(db_path, &tmp_path)?;
        std::fs::rename(&tmp_path, &backup_path)?;
        Ok(Some(backup_path))
    }

    pub fn open(path: &Path) -> Result<Self, StorageError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        let storage = Self { conn };
        storage.migrate()?;
        storage.seed_defaults()?;
        Ok(storage)
    }

    pub fn open_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        let storage = Self { conn };
        storage.migrate()?;
        storage.seed_defaults()?;
        Ok(storage)
    }

    fn migrate(&self) -> Result<(), StorageError> {
        self.conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS kv_settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at TEXT NOT NULL DEFAULT (datetime('now', 'localtime')),
                app_exe TEXT NOT NULL,
                app_title TEXT NOT NULL,
                language TEXT NOT NULL,
                duration_ms INTEGER NOT NULL,
                raw_text TEXT NOT NULL,
                cleaned_text TEXT NOT NULL,
                latency_ms INTEGER NOT NULL,
                total_ms INTEGER NOT NULL,
                starred INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS notes (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at TEXT NOT NULL DEFAULT (datetime('now', 'localtime')),
                title TEXT NOT NULL,
                body TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS dictionary (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                term TEXT NOT NULL UNIQUE,
                hint TEXT NOT NULL DEFAULT '',
                enabled INTEGER NOT NULL DEFAULT 1
            );

            CREATE TABLE IF NOT EXISTS snippets (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                trigger_phrase TEXT NOT NULL UNIQUE,
                replacement_text TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1
            );

            CREATE TABLE IF NOT EXISTS app_rules (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                process_pattern TEXT NOT NULL,
                title_pattern TEXT NOT NULL DEFAULT '',
                tone_preset TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                raw_mode INTEGER NOT NULL DEFAULT 0,
                remove_fillers INTEGER NOT NULL DEFAULT 1,
                auto_capitalize INTEGER NOT NULL DEFAULT 1,
                strip_trailing_period INTEGER NOT NULL DEFAULT 0,
                paste_shortcut TEXT NOT NULL DEFAULT 'CtrlV'
            );
            "#,
        )?;

        for col_sql in [
            "ALTER TABLE app_rules ADD COLUMN enabled INTEGER NOT NULL DEFAULT 1",
            "ALTER TABLE app_rules ADD COLUMN remove_fillers INTEGER NOT NULL DEFAULT 1",
            "ALTER TABLE app_rules ADD COLUMN auto_capitalize INTEGER NOT NULL DEFAULT 1",
            "ALTER TABLE app_rules ADD COLUMN strip_trailing_period INTEGER NOT NULL DEFAULT 0",
        ] {
            let _ = self.conn.execute(col_sql, []);
        }

        self.migrate_legacy_history_if_needed()?;
        Ok(())
    }

    fn migrate_legacy_history_if_needed(&self) -> Result<(), StorageError> {
        let mut stmt = self.conn.prepare("PRAGMA table_info(history)")?;
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))?
            .filter_map(Result::ok)
            .collect();
        drop(stmt);

        if cols.iter().any(|c| c == "latency_ms") && cols.iter().any(|c| c == "starred") {
            return Ok(());
        }

        let latency_expr = if cols.iter().any(|c| c == "ttft_ms") {
            "COALESCE(ttft_ms, 0)"
        } else {
            "0"
        };
        let starred_expr = if cols.iter().any(|c| c == "starred") {
            "COALESCE(starred, 0)"
        } else {
            "0"
        };

        self.conn.execute_batch(&format!(
            r#"
            CREATE TABLE history_migrated (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at TEXT NOT NULL DEFAULT (datetime('now', 'localtime')),
                app_exe TEXT NOT NULL,
                app_title TEXT NOT NULL,
                language TEXT NOT NULL,
                duration_ms INTEGER NOT NULL,
                raw_text TEXT NOT NULL,
                cleaned_text TEXT NOT NULL,
                latency_ms INTEGER NOT NULL,
                total_ms INTEGER NOT NULL,
                starred INTEGER NOT NULL DEFAULT 0
            );
            INSERT INTO history_migrated (id, created_at, app_exe, app_title, language, duration_ms, raw_text, cleaned_text, latency_ms, total_ms, starred)
            SELECT id, created_at, app_exe, app_title, language, duration_ms, raw_text, cleaned_text, {latency_expr}, total_ms, {starred_expr} FROM history;
            DROP TABLE history;
            ALTER TABLE history_migrated RENAME TO history;
            "#
        ))?;
        Ok(())
    }

    fn seed_defaults(&self) -> Result<(), StorageError> {
        let rule_count: i64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM app_rules", [], |r| r.get(0))?;
        if rule_count == 0 {
            let defaults = [
                ("WindowsTerminal.exe", "", TonePreset::Technical, true, true, false, false, false, PasteShortcut::CtrlShiftV),
                ("Code.exe", "", TonePreset::Technical, true, false, true, true, false, PasteShortcut::CtrlV),
                ("Slack.exe", "", TonePreset::Casual, true, false, true, true, true, PasteShortcut::CtrlV),
                ("Discord.exe", "", TonePreset::Casual, true, false, true, true, true, PasteShortcut::CtrlV),
                ("OUTLOOK.EXE", "", TonePreset::Formal, true, false, true, true, false, PasteShortcut::CtrlV),
            ];
            for (proc_pat, title_pat, tone, enabled, raw_mode, fillers, cap, strip_period, paste) in
                defaults
            {
                self.add_app_rule(&AppRule {
                    id: 0,
                    process_pattern: proc_pat.into(),
                    title_pattern: title_pat.into(),
                    tone_preset: tone,
                    enabled,
                    raw_mode,
                    remove_fillers: fillers,
                    auto_capitalize: cap,
                    strip_trailing_period: strip_period,
                    paste_shortcut: paste,
                })?;
            }
        }
        Ok(())
    }

    pub fn load_settings(&self) -> Result<AppSettings, StorageError> {
        let mut stmt = self
            .conn
            .prepare("SELECT value FROM kv_settings WHERE key = 'app_settings'")?;
        let mut rows = stmt.query([])?;
        if let Some(row) = rows.next()? {
            let json: String = row.get(0)?;
            Ok(serde_json::from_str(&json).unwrap_or_default())
        } else {
            Ok(AppSettings::default())
        }
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<(), StorageError> {
        let json = serde_json::to_string(settings)?;
        self.conn.execute(
            "INSERT INTO kv_settings (key, value) VALUES ('app_settings', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![json],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_history(
        &self,
        app_exe: &str,
        app_title: &str,
        language: &str,
        duration_ms: i64,
        raw_text: &str,
        cleaned_text: &str,
        latency_ms: i64,
        total_ms: i64,
    ) -> Result<i64, StorageError> {
        self.conn.execute(
            "INSERT INTO history (app_exe, app_title, language, duration_ms, raw_text, cleaned_text, latency_ms, total_ms, starred)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0)",
            params![
                app_exe,
                app_title,
                language,
                duration_ms,
                raw_text,
                cleaned_text,
                latency_ms,
                total_ms,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_history(
        &self,
        search: &str,
        starred_only: bool,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>, StorageError> {
        let like = format!("%{}%", search.trim());
        let starred_flag = if starred_only { 1 } else { 0 };
        let mut stmt = self.conn.prepare(
            "SELECT id, created_at, app_exe, app_title, language, duration_ms, raw_text, cleaned_text, latency_ms, total_ms, starred
             FROM history
             WHERE (?1 = '%%' OR raw_text LIKE ?1 OR cleaned_text LIKE ?1 OR app_exe LIKE ?1)
               AND (?2 = 0 OR starred = 1)
             ORDER BY id DESC
             LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![like, starred_flag, limit as i64], |r| {
            Ok(HistoryEntry {
                id: r.get(0)?,
                created_at: r.get(1)?,
                app_exe: r.get(2)?,
                app_title: r.get(3)?,
                language: r.get(4)?,
                duration_ms: r.get(5)?,
                raw_text: r.get(6)?,
                cleaned_text: r.get(7)?,
                latency_ms: r.get(8)?,
                total_ms: r.get(9)?,
                starred: r.get::<_, i64>(10)? != 0,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn get_history_stats(&self) -> Result<HistoryStats, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT cleaned_text, duration_ms, total_ms,
                    CASE WHEN created_at >= datetime('now', 'localtime', '-7 days') THEN 1 ELSE 0 END AS is_week
             FROM history",
        )?;
        let mut total_dictations = 0usize;
        let mut total_words = 0usize;
        let mut weekly_words = 0usize;
        let mut total_dur_ms = 0i64;
        let mut total_latency_ms = 0i64;

        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)? != 0,
            ))
        })?;

        for row in rows {
            let (text, dur, tot, is_week) = row?;
            let wc = text.split_whitespace().count();
            total_dictations += 1;
            total_words += wc;
            if is_week {
                weekly_words += wc;
            }
            total_dur_ms += dur.max(200);
            total_latency_ms += tot;
        }

        let avg_wpm = if total_dur_ms > 0 {
            ((total_words as f64) / ((total_dur_ms as f64) / 60_000.0)).round() as usize
        } else {
            0
        };
        let avg_total_ms = if total_dictations > 0 {
            total_latency_ms / (total_dictations as i64)
        } else {
            0
        };

        Ok(HistoryStats {
            total_dictations,
            total_words,
            weekly_words,
            avg_wpm,
            avg_total_ms,
        })
    }

    pub fn toggle_star_history(&self, id: i64) -> Result<(), StorageError> {
        self.conn.execute(
            "UPDATE history SET starred = CASE WHEN starred = 0 THEN 1 ELSE 0 END WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn delete_history_entry(&self, id: i64) -> Result<(), StorageError> {
        self.conn.execute("DELETE FROM history WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn clear_history(&self) -> Result<(), StorageError> {
        self.conn.execute("DELETE FROM history", [])?;
        Ok(())
    }

    pub fn local_today(&self) -> String {
        self.conn
            .query_row("SELECT date('now', 'localtime')", [], |r| r.get::<_, String>(0))
            .unwrap_or_default()
    }

    pub fn local_yesterday(&self) -> String {
        self.conn
            .query_row("SELECT date('now', 'localtime', '-1 day')", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap_or_default()
    }

    pub fn list_notes(&self) -> Result<Vec<NoteEntry>, StorageError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, created_at, title, body FROM notes ORDER BY id DESC")?;
        let rows = stmt.query_map([], |r| {
            Ok(NoteEntry {
                id: r.get(0)?,
                created_at: r.get(1)?,
                title: r.get(2)?,
                body: r.get(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn add_note(&self, title: &str, body: &str) -> Result<i64, StorageError> {
        self.conn.execute(
            "INSERT INTO notes (title, body) VALUES (?1, ?2)",
            params![title.trim(), body.trim()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_note(&self, id: i64, title: &str, body: &str) -> Result<(), StorageError> {
        self.conn.execute(
            "UPDATE notes SET title = ?2, body = ?3 WHERE id = ?1",
            params![id, title.trim(), body.trim()],
        )?;
        Ok(())
    }

    pub fn delete_note(&self, id: i64) -> Result<(), StorageError> {
        self.conn.execute("DELETE FROM notes WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn list_dictionary(&self) -> Result<Vec<DictionaryEntry>, StorageError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, term, hint, enabled FROM dictionary ORDER BY term COLLATE NOCASE")?;
        let rows = stmt.query_map([], |r| {
            Ok(DictionaryEntry {
                id: r.get(0)?,
                term: r.get(1)?,
                hint: r.get(2)?,
                enabled: r.get::<_, i64>(3)? != 0,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn upsert_dictionary(&self, term: &str, hint: &str, enabled: bool) -> Result<(), StorageError> {
        self.conn.execute(
            "INSERT INTO dictionary (term, hint, enabled) VALUES (?1, ?2, ?3)
             ON CONFLICT(term) DO UPDATE SET hint = excluded.hint, enabled = excluded.enabled",
            params![term.trim(), hint.trim(), if enabled { 1 } else { 0 }],
        )?;
        Ok(())
    }

    pub fn update_dictionary(
        &self,
        id: i64,
        term: &str,
        hint: &str,
        enabled: bool,
    ) -> Result<(), StorageError> {
        self.conn.execute(
            "UPDATE dictionary SET term = ?2, hint = ?3, enabled = ?4 WHERE id = ?1",
            params![id, term.trim(), hint.trim(), if enabled { 1 } else { 0 }],
        )?;
        Ok(())
    }

    pub fn delete_dictionary(&self, id: i64) -> Result<(), StorageError> {
        self.conn.execute("DELETE FROM dictionary WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn list_snippets(&self) -> Result<Vec<SnippetEntry>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, trigger_phrase, replacement_text, enabled FROM snippets ORDER BY trigger_phrase COLLATE NOCASE",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(SnippetEntry {
                id: r.get(0)?,
                trigger_phrase: r.get(1)?,
                replacement_text: r.get(2)?,
                enabled: r.get::<_, i64>(3)? != 0,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn upsert_snippet(
        &self,
        trigger: &str,
        replacement: &str,
        enabled: bool,
    ) -> Result<(), StorageError> {
        self.conn.execute(
            "INSERT INTO snippets (trigger_phrase, replacement_text, enabled) VALUES (?1, ?2, ?3)
             ON CONFLICT(trigger_phrase) DO UPDATE SET replacement_text = excluded.replacement_text, enabled = excluded.enabled",
            params![trigger.trim(), replacement, if enabled { 1 } else { 0 }],
        )?;
        Ok(())
    }

    pub fn update_snippet(
        &self,
        id: i64,
        trigger: &str,
        replacement: &str,
        enabled: bool,
    ) -> Result<(), StorageError> {
        self.conn.execute(
            "UPDATE snippets SET trigger_phrase = ?2, replacement_text = ?3, enabled = ?4 WHERE id = ?1",
            params![id, trigger.trim(), replacement, if enabled { 1 } else { 0 }],
        )?;
        Ok(())
    }

    pub fn delete_snippet(&self, id: i64) -> Result<(), StorageError> {
        self.conn.execute("DELETE FROM snippets WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn list_app_rules(&self) -> Result<Vec<AppRule>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, process_pattern, title_pattern, tone_preset, enabled, raw_mode,
                    remove_fillers, auto_capitalize, strip_trailing_period, paste_shortcut
             FROM app_rules ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            let tone_str: String = r.get(3)?;
            let paste_str: String = r.get(9)?;
            Ok(AppRule {
                id: r.get(0)?,
                process_pattern: r.get(1)?,
                title_pattern: r.get(2)?,
                tone_preset: serde_json::from_str(&format!("\"{tone_str}\"")).unwrap_or_default(),
                enabled: r.get::<_, i64>(4)? != 0,
                raw_mode: r.get::<_, i64>(5)? != 0,
                remove_fillers: r.get::<_, i64>(6)? != 0,
                auto_capitalize: r.get::<_, i64>(7)? != 0,
                strip_trailing_period: r.get::<_, i64>(8)? != 0,
                paste_shortcut: serde_json::from_str(&format!("\"{paste_str}\"")).unwrap_or_default(),
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn add_app_rule(&self, rule: &AppRule) -> Result<i64, StorageError> {
        let tone_str = serde_json::to_string(&rule.tone_preset)?
            .trim_matches('"')
            .to_string();
        let paste_str = serde_json::to_string(&rule.paste_shortcut)?
            .trim_matches('"')
            .to_string();
        self.conn.execute(
            "INSERT INTO app_rules (process_pattern, title_pattern, tone_preset, enabled, raw_mode, remove_fillers, auto_capitalize, strip_trailing_period, paste_shortcut)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                rule.process_pattern.trim(),
                rule.title_pattern.trim(),
                tone_str,
                if rule.enabled { 1 } else { 0 },
                if rule.raw_mode { 1 } else { 0 },
                if rule.remove_fillers { 1 } else { 0 },
                if rule.auto_capitalize { 1 } else { 0 },
                if rule.strip_trailing_period { 1 } else { 0 },
                paste_str,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_app_rule(&self, rule: &AppRule) -> Result<(), StorageError> {
        let tone_str = serde_json::to_string(&rule.tone_preset)?
            .trim_matches('"')
            .to_string();
        let paste_str = serde_json::to_string(&rule.paste_shortcut)?
            .trim_matches('"')
            .to_string();
        self.conn.execute(
            "UPDATE app_rules
             SET process_pattern = ?2, title_pattern = ?3, tone_preset = ?4, enabled = ?5,
                 raw_mode = ?6, remove_fillers = ?7, auto_capitalize = ?8, strip_trailing_period = ?9,
                 paste_shortcut = ?10
             WHERE id = ?1",
            params![
                rule.id,
                rule.process_pattern.trim(),
                rule.title_pattern.trim(),
                tone_str,
                if rule.enabled { 1 } else { 0 },
                if rule.raw_mode { 1 } else { 0 },
                if rule.remove_fillers { 1 } else { 0 },
                if rule.auto_capitalize { 1 } else { 0 },
                if rule.strip_trailing_period { 1 } else { 0 },
                paste_str,
            ],
        )?;
        Ok(())
    }

    pub fn delete_app_rule(&self, id: i64) -> Result<(), StorageError> {
        self.conn.execute("DELETE FROM app_rules WHERE id = ?1", params![id])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crud_history_notes_dictionary_snippets_and_rules() {
        let db = Storage::open_in_memory().unwrap();
        assert!(!db.list_app_rules().unwrap().is_empty());

        db.upsert_dictionary("Moonshine Voice", "moonshine", true).unwrap();
        let d_id = db.list_dictionary().unwrap()[0].id;
        db.update_dictionary(d_id, "Moonshine v2", "moonshine", false).unwrap();
        assert_eq!(db.list_dictionary().unwrap()[0].term, "Moonshine v2");
        assert!(!db.list_dictionary().unwrap()[0].enabled);

        db.upsert_snippet("my calendly", "https://cal.example.com/dev", true).unwrap();
        let s_id = db.list_snippets().unwrap()[0].id;
        db.update_snippet(s_id, "my cal", "https://cal.example.com", false).unwrap();
        assert_eq!(db.list_snippets().unwrap()[0].trigger_phrase, "my cal");
        assert!(!db.list_snippets().unwrap()[0].enabled);

        let id = db
            .add_history("Code.exe", "main.rs", "en", 1500, "um hello", "Hello.", 43, 95)
            .unwrap();
        assert_eq!(db.list_history("Hello", false, 10).unwrap()[0].id, id);
        db.toggle_star_history(id).unwrap();
        assert_eq!(db.list_history("", true, 10).unwrap().len(), 1);
        let stats = db.get_history_stats().unwrap();
        assert_eq!(stats.total_dictations, 1);
        assert_eq!(stats.total_words, 1);

        let n_id = db.add_note("Quick idea", "Remember to review PR").unwrap();
        db.update_note(n_id, "Updated idea", "Reviewed PR").unwrap();
        assert_eq!(db.list_notes().unwrap()[0].title, "Updated idea");
    }

    #[test]
    fn migrates_legacy_history_schema_with_ttft_ms() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at TEXT NOT NULL DEFAULT (datetime('now', 'localtime')),
                app_exe TEXT NOT NULL,
                app_title TEXT NOT NULL,
                language TEXT NOT NULL,
                duration_ms INTEGER NOT NULL,
                raw_text TEXT NOT NULL,
                cleaned_text TEXT NOT NULL,
                ttft_ms INTEGER NOT NULL,
                total_ms INTEGER NOT NULL,
                used_llm INTEGER NOT NULL
            );",
        )
        .unwrap();
        let storage = Storage { conn };
        storage.migrate().unwrap();
        let id = storage
            .add_history("Code.exe", "main.rs", "en", 1200, "raw", "Cleaned.", 40, 90)
            .unwrap();
        let rows = storage.list_history("", false, 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, id);
    }

    #[test]
    fn backup_db_before_upgrade_checkpoints_wal_and_creates_snapshot() {
        let tmp = std::env::temp_dir().join(format!("murmur_db_bak_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let db_path = tmp.join("murmur.db");

        {
            let db = Storage::open(&db_path).unwrap();
            db.add_note("Test", "Before upgrade").unwrap();
        }

        let bak = Storage::backup_db_before_upgrade(&db_path, "0.1.0")
            .unwrap()
            .unwrap();
        assert!(bak.is_file());
        let restored = Storage::open(&bak).unwrap();
        assert_eq!(restored.list_notes().unwrap()[0].body, "Before upgrade");
        drop(restored);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn concurrent_connections_complete_writes_under_busy_timeout() {
        let tmp = std::env::temp_dir().join(format!("murmur_db_busy_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let db_path = tmp.join("murmur.db");

        let db1 = Storage::open(&db_path).unwrap();
        let p2 = db_path.clone();
        let h = std::thread::spawn(move || {
            let db2 = Storage::open(&p2).unwrap();
            for i in 0..20 {
                db2.add_note(&format!("T2-{i}"), "body").unwrap();
            }
        });
        for i in 0..20 {
            db1.add_note(&format!("T1-{i}"), "body").unwrap();
        }
        h.join().unwrap();
        assert_eq!(db1.list_notes().unwrap().len(), 40);
        drop(db1);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn settings_round_trip_persists_hide_tray_icon() {
        let db = Storage::open_in_memory().unwrap();
        assert!(!db.load_settings().unwrap().hide_tray_icon);
        let settings = AppSettings {
            hide_tray_icon: true,
            ..Default::default()
        };
        db.save_settings(&settings).unwrap();
        assert!(db.load_settings().unwrap().hide_tray_icon);
    }
}
