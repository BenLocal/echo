//! SQLite WAL persistence and FTS5 trigram full-text search for Echo sessions and segments.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};

use crate::config::dir_byte_size;
use crate::types::{SearchHitDto, SegmentDto, SessionSummary, StorageStatsDto};

/// Thread-safe SQLite database handle backed by WAL mode and FTS5 trigram indexing.
pub struct Database {
    conn: Mutex<Connection>,
    db_path: PathBuf,
}

/// Returns current Unix timestamp in milliseconds.
pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl Database {
    /// Opens or creates `<data_dir>/echo.db`, initializes WAL mode and runs schema migrations.
    pub fn open(data_dir: &Path) -> Result<Self> {
        let db_path = data_dir.join("echo.db");
        let conn = Connection::open(&db_path)
            .with_context(|| format!("failed to open SQLite database at {}", db_path.display()))?;
        let db = Self {
            conn: Mutex::new(conn),
            db_path,
        };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                source_type TEXT NOT NULL,
                status TEXT NOT NULL,
                codec TEXT NOT NULL DEFAULT 'FLAC 16kHz',
                asr_provider TEXT NOT NULL,
                audio_path TEXT NOT NULL,
                audio_byte_size INTEGER NOT NULL DEFAULT 0,
                started_at INTEGER NOT NULL,
                ended_at INTEGER,
                duration_ms INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS segments (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                start_ms INTEGER NOT NULL,
                end_ms INTEGER NOT NULL,
                text TEXT NOT NULL,
                speaker TEXT,
                is_final INTEGER NOT NULL DEFAULT 1,
                is_bookmarked INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_segments_session_time
                ON segments(session_id, start_ms);

            CREATE VIRTUAL TABLE IF NOT EXISTS segments_fts USING fts5(
                text,
                content='segments',
                content_rowid='id',
                tokenize='trigram'
            );

            CREATE TRIGGER IF NOT EXISTS segments_ai AFTER INSERT ON segments BEGIN
                INSERT INTO segments_fts(rowid, text) VALUES (new.id, new.text);
            END;

            CREATE TRIGGER IF NOT EXISTS segments_ad AFTER DELETE ON segments BEGIN
                INSERT INTO segments_fts(segments_fts, rowid, text) VALUES('delete', old.id, old.text);
            END;

            CREATE TRIGGER IF NOT EXISTS segments_au AFTER UPDATE OF text ON segments BEGIN
                INSERT INTO segments_fts(segments_fts, rowid, text) VALUES('delete', old.id, old.text);
                INSERT INTO segments_fts(rowid, text) VALUES (new.id, new.text);
            END;
            "#,
        )?;
        Ok(())
    }

    /// Inserts a new session row.
    #[allow(clippy::too_many_arguments)]
    pub fn create_session(
        &self,
        id: &str,
        title: &str,
        source_type: &str,
        status: &str,
        codec: &str,
        asr_provider: &str,
        audio_path: &str,
        started_at: i64,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            r#"
            INSERT INTO sessions (
                id, title, source_type, status, codec, asr_provider,
                audio_path, audio_byte_size, started_at, ended_at, duration_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, NULL, 0)
            "#,
            params![
                id,
                title,
                source_type,
                status,
                codec,
                asr_provider,
                audio_path,
                started_at
            ],
        )?;
        Ok(())
    }

    /// Periodically updates the in-progress session duration during recording.
    pub fn update_session_progress(&self, id: &str, duration_ms: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE sessions SET duration_ms = ?2 WHERE id = ?1",
            params![id, duration_ms.max(0)],
        )?;
        Ok(())
    }

    /// Updates session lifecycle status (`"recording"`, `"paused"`, `"completed"`, `"recovered"`).
    pub fn set_session_status(&self, id: &str, status: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE sessions SET status = ?2 WHERE id = ?1",
            params![id, status],
        )?;
        Ok(())
    }

    /// Marks a session finalized with its encoded audio metadata.
    pub fn finalize_session(
        &self,
        id: &str,
        audio_path: &str,
        audio_byte_size: i64,
        ended_at: i64,
        duration_ms: i64,
        status: &str,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            r#"
            UPDATE sessions
               SET audio_path = ?2,
                   audio_byte_size = ?3,
                   ended_at = ?4,
                   duration_ms = ?5,
                   status = ?6
             WHERE id = ?1
            "#,
            params![
                id,
                audio_path,
                audio_byte_size.max(0),
                ended_at,
                duration_ms.max(0),
                status
            ],
        )?;
        Ok(())
    }

    /// Renames a session title.
    pub fn rename_session(&self, id: &str, title: &str) -> Result<bool> {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return Ok(false);
        }
        let conn = self.conn.lock().unwrap();
        let rows = conn.execute(
            "UPDATE sessions SET title = ?2 WHERE id = ?1",
            params![id, trimmed],
        )?;
        Ok(rows > 0)
    }

    /// Deletes a session (cascading to segments and FTS5) and returns its `audio_path` for disk cleanup.
    pub fn delete_session(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let audio_path: Option<String> = conn
            .query_row(
                "SELECT audio_path FROM sessions WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?;
        if audio_path.is_some() {
            conn.execute("DELETE FROM sessions WHERE id = ?1", params![id])?;
        }
        Ok(audio_path)
    }

    /// Lists sessions left in `'recording'` or `'paused'` status (for crash recovery).
    pub fn list_unfinished_sessions(&self) -> Result<Vec<SessionSummary>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            r#"
            SELECT s.id, s.title, s.source_type, s.status, s.codec, s.asr_provider,
                   s.audio_path, s.audio_byte_size, s.started_at, s.ended_at, s.duration_ms,
                   COUNT(seg.id) AS segment_count,
                   COALESCE(SUM(CASE WHEN seg.is_bookmarked = 1 THEN 1 ELSE 0 END), 0) AS bookmark_count
              FROM sessions s
              LEFT JOIN segments seg ON seg.session_id = s.id
             WHERE s.status IN ('recording', 'paused')
             GROUP BY s.id
             ORDER BY s.started_at DESC
            "#,
        )?;
        let rows = stmt.query_map([], map_session_summary)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Fetches a single session summary by ID.
    pub fn get_session(&self, id: &str) -> Result<Option<SessionSummary>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            r#"
            SELECT s.id, s.title, s.source_type, s.status, s.codec, s.asr_provider,
                   s.audio_path, s.audio_byte_size, s.started_at, s.ended_at, s.duration_ms,
                   COUNT(seg.id) AS segment_count,
                   COALESCE(SUM(CASE WHEN seg.is_bookmarked = 1 THEN 1 ELSE 0 END), 0) AS bookmark_count
              FROM sessions s
              LEFT JOIN segments seg ON seg.session_id = s.id
             WHERE s.id = ?1
             GROUP BY s.id
            "#,
        )?;
        stmt.query_row(params![id], map_session_summary)
            .optional()
            .map_err(Into::into)
    }

    /// Lists sessions ordered newest-first, optionally filtered by a text query across titles and segments.
    pub fn list_sessions(
        &self,
        query: Option<&str>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<SessionSummary>> {
        let conn = self.conn.lock().unwrap();
        let q = query.map(str::trim).filter(|s| !s.is_empty());

        let mut out = Vec::new();
        if let Some(q_str) = q {
            let like_pattern = format!("%{}%", escape_like(q_str));
            let mut stmt = conn.prepare(
                r#"
                SELECT s.id, s.title, s.source_type, s.status, s.codec, s.asr_provider,
                       s.audio_path, s.audio_byte_size, s.started_at, s.ended_at, s.duration_ms,
                       COUNT(seg.id) AS segment_count,
                       COALESCE(SUM(CASE WHEN seg.is_bookmarked = 1 THEN 1 ELSE 0 END), 0) AS bookmark_count
                  FROM sessions s
                  LEFT JOIN segments seg ON seg.session_id = s.id
                 WHERE LOWER(s.title) LIKE LOWER(?1) ESCAPE '\'
                    OR EXISTS (
                        SELECT 1 FROM segments m
                         WHERE m.session_id = s.id
                           AND LOWER(m.text) LIKE LOWER(?1) ESCAPE '\'
                    )
                 GROUP BY s.id
                 ORDER BY s.started_at DESC
                 LIMIT ?2 OFFSET ?3
                "#,
            )?;
            let rows = stmt.query_map(params![like_pattern, limit, offset], map_session_summary)?;
            for r in rows {
                out.push(r?);
            }
        } else {
            let mut stmt = conn.prepare(
                r#"
                SELECT s.id, s.title, s.source_type, s.status, s.codec, s.asr_provider,
                       s.audio_path, s.audio_byte_size, s.started_at, s.ended_at, s.duration_ms,
                       COUNT(seg.id) AS segment_count,
                       COALESCE(SUM(CASE WHEN seg.is_bookmarked = 1 THEN 1 ELSE 0 END), 0) AS bookmark_count
                  FROM sessions s
                  LEFT JOIN segments seg ON seg.session_id = s.id
                 GROUP BY s.id
                 ORDER BY s.started_at DESC
                 LIMIT ?1 OFFSET ?2
                "#,
            )?;
            let rows = stmt.query_map(params![limit, offset], map_session_summary)?;
            for r in rows {
                out.push(r?);
            }
        }
        Ok(out)
    }

    /// Inserts a transcript segment and returns the persisted DTO.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_segment(
        &self,
        session_id: &str,
        start_ms: i64,
        end_ms: i64,
        text: &str,
        speaker: Option<&str>,
        is_final: bool,
        is_bookmarked: bool,
    ) -> Result<SegmentDto> {
        let created_at = now_unix_ms();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            r#"
            INSERT INTO segments (
                session_id, start_ms, end_ms, text, speaker, is_final, is_bookmarked, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            "#,
            params![
                session_id,
                start_ms.max(0),
                end_ms.max(start_ms.max(0)),
                text,
                speaker,
                if is_final { 1 } else { 0 },
                if is_bookmarked { 1 } else { 0 },
                created_at
            ],
        )?;
        let id = conn.last_insert_rowid();
        Ok(SegmentDto {
            id,
            session_id: session_id.to_owned(),
            start_ms: start_ms.max(0),
            end_ms: end_ms.max(start_ms.max(0)),
            text: text.to_owned(),
            speaker: speaker.map(ToOwned::to_owned),
            is_final,
            is_bookmarked,
            created_at,
        })
    }

    /// Returns all segments for `session_id` ordered chronologically.
    pub fn get_session_segments(&self, session_id: &str) -> Result<Vec<SegmentDto>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            r#"
            SELECT id, session_id, start_ms, end_ms, text, speaker, is_final, is_bookmarked, created_at
              FROM segments
             WHERE session_id = ?1
             ORDER BY start_ms ASC, id ASC
            "#,
        )?;
        let rows = stmt.query_map(params![session_id], map_segment)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Toggles the `is_bookmarked` flag of a segment and returns its new state.
    pub fn toggle_bookmark(&self, segment_id: i64) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let current: Option<i64> = conn
            .query_row(
                "SELECT is_bookmarked FROM segments WHERE id = ?1",
                params![segment_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(cur) = current else {
            return Ok(false);
        };
        let next = cur == 0;
        conn.execute(
            "UPDATE segments SET is_bookmarked = ?2 WHERE id = ?1",
            params![segment_id, if next { 1 } else { 0 }],
        )?;
        Ok(next)
    }

    /// Deletes a single transcript segment (and its FTS5 index row) and returns its `session_id`.
    pub fn delete_segment(&self, segment_id: i64) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let session_id: Option<String> = conn
            .query_row(
                "SELECT session_id FROM segments WHERE id = ?1",
                params![segment_id],
                |row| row.get(0),
            )
            .optional()?;
        if session_id.is_some() {
            conn.execute("DELETE FROM segments WHERE id = ?1", params![segment_id])?;
        }
        Ok(session_id)
    }

    /// Marks the latest segment in `session_id` as bookmarked and returns its ID.
    pub fn bookmark_latest(&self, session_id: &str) -> Result<Option<i64>> {
        let conn = self.conn.lock().unwrap();
        let seg_id: Option<i64> = conn
            .query_row(
                r#"
                SELECT id FROM segments
                 WHERE session_id = ?1
                 ORDER BY start_ms DESC, id DESC
                 LIMIT 1
                "#,
                params![session_id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = seg_id {
            conn.execute(
                "UPDATE segments SET is_bookmarked = 1 WHERE id = ?1",
                params![id],
            )?;
        }
        Ok(seg_id)
    }

    /// Searches segments using SQLite FTS5 `trigram` (for >= 3 chars) or `LIKE` fallback (for 1-2 chars).
    pub fn search_segments(
        &self,
        query: &str,
        session_id: Option<&str>,
    ) -> Result<Vec<SearchHitDto>> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }

        let conn = self.conn.lock().unwrap();
        let char_count = trimmed.chars().count();
        let mut out = Vec::new();

        if char_count >= 3 {
            let fts_expr = format!("\"{}\"", trimmed.replace('"', "\"\""));
            let sql = if session_id.is_some() {
                r#"
                SELECT seg.session_id, s.title, seg.id, seg.start_ms, seg.end_ms, seg.text, seg.is_bookmarked
                  FROM segments_fts
                  JOIN segments seg ON seg.id = segments_fts.rowid
                  JOIN sessions s ON s.id = seg.session_id
                 WHERE segments_fts MATCH ?1
                   AND seg.session_id = ?2
                 ORDER BY s.started_at DESC, seg.start_ms ASC
                 LIMIT 200
                "#
            } else {
                r#"
                SELECT seg.session_id, s.title, seg.id, seg.start_ms, seg.end_ms, seg.text, seg.is_bookmarked
                  FROM segments_fts
                  JOIN segments seg ON seg.id = segments_fts.rowid
                  JOIN sessions s ON s.id = seg.session_id
                 WHERE segments_fts MATCH ?1
                 ORDER BY s.started_at DESC, seg.start_ms ASC
                 LIMIT 200
                "#
            };
            let mut stmt = conn.prepare(sql)?;
            let rows = if let Some(sid) = session_id {
                stmt.query_map(params![fts_expr, sid], map_search_hit)?
            } else {
                stmt.query_map(params![fts_expr], map_search_hit)?
            };
            for r in rows {
                out.push(r?);
            }
        } else {
            let like_pattern = format!("%{}%", escape_like(trimmed));
            let sql = if session_id.is_some() {
                r#"
                SELECT seg.session_id, s.title, seg.id, seg.start_ms, seg.end_ms, seg.text, seg.is_bookmarked
                  FROM segments seg
                  JOIN sessions s ON s.id = seg.session_id
                 WHERE LOWER(seg.text) LIKE LOWER(?1) ESCAPE '\'
                   AND seg.session_id = ?2
                 ORDER BY s.started_at DESC, seg.start_ms ASC
                 LIMIT 200
                "#
            } else {
                r#"
                SELECT seg.session_id, s.title, seg.id, seg.start_ms, seg.end_ms, seg.text, seg.is_bookmarked
                  FROM segments seg
                  JOIN sessions s ON s.id = seg.session_id
                 WHERE LOWER(seg.text) LIKE LOWER(?1) ESCAPE '\'
                 ORDER BY s.started_at DESC, seg.start_ms ASC
                 LIMIT 200
                "#
            };
            let mut stmt = conn.prepare(sql)?;
            let rows = if let Some(sid) = session_id {
                stmt.query_map(params![like_pattern, sid], map_search_hit)?
            } else {
                stmt.query_map(params![like_pattern], map_search_hit)?
            };
            for r in rows {
                out.push(r?);
            }
        }

        Ok(out)
    }

    /// Rebuilds the FTS5 trigram full-text index from the `segments` content table.
    pub fn rebuild_fts_index(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO segments_fts(segments_fts) VALUES('rebuild')",
            [],
        )?;
        Ok(())
    }

    /// Computes exact storage statistics across audio files, SQLite database, and local models.
    pub fn storage_stats(&self, data_dir: &Path) -> Result<StorageStatsDto> {
        let audio_bytes = dir_byte_size(&data_dir.join("audio"));
        let model_bytes = dir_byte_size(&data_dir.join("models"));
        let mut db_bytes = file_len(&self.db_path);
        db_bytes += file_len(&PathBuf::from(format!("{}-wal", self.db_path.display())));
        db_bytes += file_len(&PathBuf::from(format!("{}-shm", self.db_path.display())));

        let conn = self.conn.lock().unwrap();
        let session_count: u32 =
            conn.query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))?;
        let segment_count: u32 =
            conn.query_row("SELECT COUNT(*) FROM segments", [], |row| row.get(0))?;

        Ok(StorageStatsDto {
            data_dir: data_dir.to_string_lossy().into_owned(),
            audio_bytes,
            db_bytes,
            model_bytes,
            total_bytes: audio_bytes + db_bytes + model_bytes,
            session_count,
            segment_count,
        })
    }
}

fn file_len(path: &Path) -> i64 {
    fs::metadata(path).map(|m| m.len() as i64).unwrap_or(0)
}

fn escape_like(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn map_session_summary(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionSummary> {
    Ok(SessionSummary {
        id: row.get(0)?,
        title: row.get(1)?,
        source_type: row.get(2)?,
        status: row.get(3)?,
        codec: row.get(4)?,
        asr_provider: row.get(5)?,
        audio_path: row.get(6)?,
        audio_byte_size: row.get(7)?,
        started_at: row.get(8)?,
        ended_at: row.get(9)?,
        duration_ms: row.get(10)?,
        segment_count: row.get(11)?,
        bookmark_count: row.get(12)?,
    })
}

fn map_segment(row: &rusqlite::Row<'_>) -> rusqlite::Result<SegmentDto> {
    let is_final_i: i64 = row.get(6)?;
    let is_bookmarked_i: i64 = row.get(7)?;
    Ok(SegmentDto {
        id: row.get(0)?,
        session_id: row.get(1)?,
        start_ms: row.get(2)?,
        end_ms: row.get(3)?,
        text: row.get(4)?,
        speaker: row.get(5)?,
        is_final: is_final_i != 0,
        is_bookmarked: is_bookmarked_i != 0,
        created_at: row.get(8)?,
    })
}

fn map_search_hit(row: &rusqlite::Row<'_>) -> rusqlite::Result<SearchHitDto> {
    let is_bookmarked_i: i64 = row.get(6)?;
    Ok(SearchHitDto {
        session_id: row.get(0)?,
        session_title: row.get(1)?,
        segment_id: row.get(2)?,
        start_ms: row.get(3)?,
        end_ms: row.get(4)?,
        text: row.get(5)?,
        is_bookmarked: is_bookmarked_i != 0,
    })
}
