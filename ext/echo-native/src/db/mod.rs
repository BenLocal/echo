//! SQLite WAL persistence and FTS5 trigram full-text search for Echo sessions and segments.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use crate::config::dir_byte_size;
use crate::types::{ArchivePage, SearchHitDto, SegmentDto, SessionSummary, StorageStatsDto};

const SUMMARY_FIELDS: &str = " id, title, source_type, status, codec, asr_provider,
    audio_path, audio_byte_size, started_at, ended_at, duration_ms, segment_count, bookmark_count";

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
        let mut conn = self.conn.lock().unwrap();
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

            CREATE INDEX IF NOT EXISTS idx_sessions_newest ON sessions(started_at DESC, id);
            CREATE INDEX IF NOT EXISTS idx_segments_session_time
                ON segments(session_id, start_ms);
            "#,
        )?;
        // Upgrade old archives exactly once. Take the write lock before inspecting
        // the schema so two processes cannot both start the same migration.
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !tx.column_exists(None, "sessions", "first_segment")? {
            if !tx.column_exists(None, "sessions", "segment_count")? {
                tx.execute_batch(
                    "ALTER TABLE sessions ADD COLUMN segment_count INTEGER NOT NULL DEFAULT 0;
                     ALTER TABLE sessions ADD COLUMN bookmark_count INTEGER NOT NULL DEFAULT 0;",
                )?;
            }
            tx.execute_batch(
                "ALTER TABLE sessions ADD COLUMN first_segment INTEGER;
                 ALTER TABLE sessions ADD COLUMN last_segment INTEGER;
                 UPDATE sessions SET (segment_count, bookmark_count, first_segment, last_segment) = (
                     SELECT count(*), coalesce(sum(is_bookmarked = 1), 0), min(id), max(id)
                     FROM segments WHERE session_id = sessions.id
                 );
                 DROP TRIGGER IF EXISTS count_insert;
                 DROP TRIGGER IF EXISTS count_delete;
                 DROP TRIGGER IF EXISTS count_update;",
            )?;
            // Bounds need only enclose the remaining IDs. Deletes never shrink
            // them. A moved line or a gap is checked against the actual owner.
            const INC: &str = "
                UPDATE sessions SET segment_count = segment_count + 1,
                    bookmark_count = bookmark_count + (new.is_bookmarked = 1),
                    first_segment = min(ifnull(first_segment, new.id), new.id),
                    last_segment = max(ifnull(last_segment, new.id), new.id)
                WHERE id = new.session_id;";
            const DEC: &str = "
                UPDATE sessions SET segment_count = segment_count - 1,
                    bookmark_count = bookmark_count - (old.is_bookmarked = 1)
                WHERE id = old.session_id;";
            tx.execute_batch(&format!(
                "
                CREATE TRIGGER count_insert AFTER INSERT ON segments BEGIN {INC} END;
                CREATE TRIGGER count_delete AFTER DELETE ON segments BEGIN {DEC} END;
                CREATE TRIGGER count_update AFTER UPDATE OF is_bookmarked, session_id, id
                  ON segments BEGIN {DEC} {INC} END;"
            ))?;
        }
        // A trigram prefix covers any 1-2 character substring if we pad
        // just the indexed text. A trimmed query cannot end in the padding.
        // The external-content view keeps FTS rebuilds and deletes identical.
        let padded = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='view' AND name='searchable_segments')",
            [], |row| row.get::<_, bool>(0),
        )?;
        if !padded {
            tx.execute_batch(
                "DROP TRIGGER IF EXISTS segments_ai;
                 DROP TRIGGER IF EXISTS segments_ad;
                 DROP TRIGGER IF EXISTS segments_au;
                 DROP TABLE IF EXISTS segments_fts;
                 CREATE VIEW searchable_segments AS SELECT id, text || '  ' AS text FROM segments;
                 CREATE VIRTUAL TABLE segments_fts USING fts5(
                     text, content='searchable_segments', content_rowid='id', tokenize='trigram'
                 );
                 INSERT INTO segments_fts(segments_fts) VALUES('rebuild');
                 CREATE TRIGGER segments_ai AFTER INSERT ON segments BEGIN
                     INSERT INTO segments_fts(rowid, text) VALUES (new.id, new.text || '  ');
                 END;
                 CREATE TRIGGER segments_ad AFTER DELETE ON segments BEGIN
                     INSERT INTO segments_fts(segments_fts, rowid, text) VALUES('delete', old.id, old.text || '  ');
                 END;
                 CREATE TRIGGER segments_au AFTER UPDATE OF text, id ON segments BEGIN
                     INSERT INTO segments_fts(segments_fts, rowid, text) VALUES('delete', old.id, old.text || '  ');
                     INSERT INTO segments_fts(rowid, text) VALUES (new.id, new.text || '  ');
                 END;"
            )?;
        }
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS waveform_cache (
                 session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
                 stamp TEXT NOT NULL, peaks BLOB NOT NULL
             ) WITHOUT ROWID;
             CREATE VIRTUAL TABLE temp.trigrams USING fts5vocab(main, segments_fts, instance);",
        )?;
        tx.commit()?;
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
        let mut stmt = conn.prepare_cached(
            "INSERT INTO sessions (
                id, title, source_type, status, codec, asr_provider,
                audio_path, audio_byte_size, started_at, ended_at, duration_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, NULL, 0)",
        )?;
        stmt.execute(params![
            id,
            title,
            source_type,
            status,
            codec,
            asr_provider,
            audio_path,
            started_at
        ])?;
        Ok(())
    }

    /// Periodically updates the in-progress session duration during recording.
    pub fn update_session_progress(&self, id: &str, duration_ms: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare_cached("UPDATE sessions SET duration_ms = ?2 WHERE id = ?1")?;
        stmt.execute(params![id, duration_ms.max(0)])?;
        Ok(())
    }

    /// Updates session lifecycle status (`"recording"`, `"paused"`, `"completed"`, `"recovered"`).
    pub fn set_session_status(&self, id: &str, status: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare_cached("UPDATE sessions SET status = ?2 WHERE id = ?1")?;
        let changed = stmt.execute(params![id, status])?;
        anyhow::ensure!(changed == 1, "recording session missing");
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
        let mut stmt = conn.prepare_cached(
            "UPDATE sessions
                SET audio_path = ?2,
                    audio_byte_size = ?3,
                    ended_at = ?4,
                    duration_ms = ?5,
                    status = ?6
              WHERE id = ?1",
        )?;
        stmt.execute(params![
            id,
            audio_path,
            audio_byte_size.max(0),
            ended_at,
            duration_ms.max(0),
            status
        ])?;
        Ok(())
    }

    /// Renames a session title.
    pub fn rename_session(&self, id: &str, title: &str) -> Result<bool> {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return Ok(false);
        }
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare_cached("UPDATE sessions SET title = ?2 WHERE id = ?1")?;
        let rows = stmt.execute(params![id, trimmed])?;
        Ok(rows > 0)
    }

    /// Deletes a session (cascading to segments and FTS5) and returns its `audio_path` for disk cleanup.
    pub fn delete_session(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare_cached("DELETE FROM sessions WHERE id = ?1 RETURNING audio_path")?;
        Ok(stmt.query_row([id], |row| row.get(0)).optional()?)
    }

    pub fn list_unfinished_sessions(&self) -> Result<Vec<SessionSummary>> {
        self.summaries(
            "WHERE status IN ('recording', 'paused') ORDER BY started_at DESC, id",
            [],
        )
    }

    pub fn get_session(&self, id: &str) -> Result<Option<SessionSummary>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {SUMMARY_FIELDS} FROM sessions WHERE id = ?1"
        ))?;
        Ok(stmt.query_row([id], map_session_summary).optional()?)
    }

    fn summaries(&self, clause: &str, args: impl rusqlite::Params) -> Result<Vec<SessionSummary>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare_cached(&format!("SELECT {SUMMARY_FIELDS} FROM sessions {clause}"))?;
        Ok(stmt
            .query_map(args, map_session_summary)?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Search titles and full transcripts, including matches beyond the first 200 hits.
    pub fn list_sessions(
        &self,
        query: Option<&str>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<SessionSummary>> {
        const PAGE: &str = "ORDER BY started_at DESC, id LIMIT ?1 OFFSET ?2";
        let Some(q) = query.map(str::trim).filter(|s| !s.is_empty()) else {
            return self.summaries(PAGE, [limit, offset]);
        };
        let conn = self.conn.lock().unwrap();
        SearchPlan::new(&conn, q)?.sessions(limit, offset)
    }

    pub fn search_archive(&self, query: &str) -> Result<ArchivePage> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(ArchivePage {
                sessions: self.list_sessions(None, 200, 0)?,
                hits: vec![],
            });
        }
        // A final segment can arrive between two separate native commands.
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let plan = SearchPlan::new(&tx, q)?;
        let page = match plan.bounded_page()? {
            Some(page) => page,
            None => ArchivePage {
                sessions: plan.sessions(200, 0)?,
                hits: plan.hits(None)?,
            },
        };
        tx.commit()?;
        Ok(page)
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
        let mut stmt = conn.prepare_cached(
            "INSERT INTO segments (
                session_id, start_ms, end_ms, text, speaker, is_final, is_bookmarked, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?;
        stmt.execute(params![
            session_id,
            start_ms.max(0),
            end_ms.max(start_ms.max(0)),
            text,
            speaker,
            is_final,
            is_bookmarked,
            created_at
        ])?;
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
        let mut stmt = conn.prepare_cached(
            "SELECT id, session_id, start_ms, end_ms, text, speaker, is_final, is_bookmarked, created_at
               FROM segments
              WHERE session_id = ?1
              ORDER BY start_ms ASC, id ASC",
        )?;
        Ok(stmt
            .query_map([session_id], map_segment)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn toggle_bookmark(&self, segment_id: i64) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare_cached(
            "UPDATE segments SET is_bookmarked = NOT is_bookmarked WHERE id = ?1 RETURNING is_bookmarked",
        )?;
        Ok(stmt
            .query_row([segment_id], |row| row.get(0))
            .optional()?
            .unwrap_or(false))
    }

    pub fn delete_segment(&self, segment_id: i64) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare_cached("DELETE FROM segments WHERE id = ?1 RETURNING session_id")?;
        Ok(stmt.query_row([segment_id], |row| row.get(0)).optional()?)
    }

    pub fn bookmark_latest(&self, session_id: &str) -> Result<Option<i64>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare_cached(
            "UPDATE segments SET is_bookmarked = 1 WHERE id = (
                 SELECT id FROM segments WHERE session_id = ?1
                 ORDER BY start_ms DESC, id DESC LIMIT 1
             ) RETURNING id",
        )?;
        Ok(stmt.query_row([session_id], |row| row.get(0)).optional()?)
    }

    /// Use FTS5 for literal phrases and escaped LIKE for shorter queries.
    pub fn search_segments(
        &self,
        query: &str,
        session_id: Option<&str>,
    ) -> Result<Vec<SearchHitDto>> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.conn.lock().unwrap();
        SearchPlan::new(&conn, q)?.hits(session_id)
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

    // Only legacy recordings without an embedded preview use this table.
    // Never hold the connection while decoding or require a successful cache
    // write for playback (a concurrent deletion can invalidate the FK).
    pub(crate) fn cached_peaks(
        &self,
        id: &str,
        stamp: &str,
        bins: usize,
        decode: impl FnOnce() -> Result<Vec<f64>>,
    ) -> Result<Vec<f64>> {
        let cached = {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare_cached(
                "SELECT peaks FROM waveform_cache WHERE session_id=?1 AND stamp=?2",
            )?;
            stmt.query_row([id, stamp], |row| row.get::<_, Vec<u8>>(0))
        };
        if let Ok(blob) = cached
            && blob.len() == bins * 8
        {
            let peaks: Vec<_> = blob
                .as_chunks::<8>()
                .0
                .iter()
                .map(|b| f64::from_le_bytes(*b))
                .collect();
            if peaks.iter().all(|v| (0.0..=1.0).contains(v)) {
                return Ok(peaks);
            }
        }
        let peaks = decode()?;
        let blob: Vec<_> = peaks.iter().flat_map(|v| v.to_le_bytes()).collect();
        let conn = self.conn.lock().unwrap();
        if let Err(err) = conn
            .prepare_cached("INSERT OR REPLACE INTO waveform_cache VALUES (?1, ?2, ?3)")
            .and_then(|mut s| s.execute(params![id, stamp, blob]))
        {
            log::warn!("waveform cache: {err}");
        }
        Ok(peaks)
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

/// ?1 is a literal LIKE pattern. ?2, when present, restricts the candidate rowids.
/// Preserve the original FTS Unicode folding for hits and SQLite LIKE for titles
/// and short queries. Sampling affects the plan only, never the result set.
struct SearchPlan<'a> {
    conn: &'a Connection,
    pattern: String,
    term: Option<String>,
    source: Option<&'static str>,
    literal: Option<String>,
    session_filter: &'static str,
    hit_filter: &'static str,
}

impl<'a> SearchPlan<'a> {
    fn new(conn: &'a Connection, q: &str) -> Result<Self> {
        const LIKE: &str = r"seg.text LIKE ?1 ESCAPE '\'";
        const FTS: &str = "segments_fts JOIN segments seg
                       ON seg.id=segments_fts.rowid AND segments_fts MATCH ?2";
        let long = q.chars().nth(2).is_some();
        let basic = q.chars().all(simple_char);
        let scan = Self {
            conn,
            pattern: like_pattern(q),
            term: None,
            source: None,
            literal: None,
            session_filter: LIKE,
            hit_filter: LIKE,
        };
        if q.contains('\0') || !long && !basic {
            return Ok(scan);
        }
        let pattern = &scan.pattern;

        // Sample one rowid in each of 19 strata. Cycling the offset with a
        // coprime stride avoids always hitting the same position in repeated
        // recordings. Gaps and skew can change the plan, never the results.
        let prefix = &q[..q.char_indices().nth(3).map_or(q.len(), |(i, _)| i)];
        let suffix = &q[q.char_indices().nth_back(2).map_or(0, |(i, _)| i)..];
        let (full, head, tail) = if basic {
            conn.prepare_cached(
                r"
        WITH RECURSIVE sample(id, step, n) AS (
            SELECT lo, max(1,(hi-lo)/19), 0
              FROM (SELECT (SELECT min(id) FROM segments) lo, (SELECT max(id) FROM segments) hi)
            UNION ALL SELECT id+step, step, n+1 FROM sample WHERE n<18
        )
        SELECT count(*) FILTER (WHERE text LIKE ?1 ESCAPE '\'),
               count(*) FILTER (WHERE instr(lower(text), ?2)),
               count(*) FILTER (WHERE instr(lower(text), ?3))
        FROM sample CROSS JOIN segments seg ON seg.id=sample.id + step*((n*11)%19)/19",
            )?
            .query_row(
                params![
                    pattern,
                    prefix.to_ascii_lowercase(),
                    suffix.to_ascii_lowercase()
                ],
                |row| {
                    Ok((
                        row.get::<_, i32>(0)?,
                        row.get::<_, i32>(1)?,
                        row.get::<_, i32>(2)?,
                    ))
                },
            )?
        } else {
            (0, 0, 0)
        };
        // Among these query characters only ASCII k/s have extra non-ASCII
        // equivalents under FTS5. Short keywords and the sidebar always use LIKE.
        let verify = if long && q.contains(['k', 'K', 's', 'S']) {
            r"(seg.text LIKE ?1 ESCAPE '\' OR ((instr(seg.text,'K') OR instr(seg.text,'ſ'))
             AND replace(replace(seg.text,'K','k'),'ſ','s') LIKE ?1 ESCAPE '\'))"
        } else {
            LIKE
        };
        // Avoid sorting and joining a large posting list for frequent phrases.
        if full >= 2 {
            return Ok(Self {
                hit_filter: verify,
                ..scan
            });
        }
        if !long {
            // A single segment can have multiple matching trigrams.
            const SHORT: &str = r"seg.text LIKE ?1 ESCAPE '\' AND seg.id IN (
                SELECT doc FROM trigrams WHERE term >= ?2 AND term < (?2 || x'FF'))";
            return Ok(Self {
                session_filter: SHORT,
                hit_filter: SHORT,
                term: Some(q.to_ascii_lowercase()),
                source: Some("segments seg"),
                ..scan
            });
        }
        // Long queries have a single posting per matching row. Join it directly.
        // A rare endpoint can replace an expensive full phrase intersection.
        let (anchor, filter) = if head != tail && head.min(tail) < 2 {
            (if head < tail { prefix } else { suffix }, verify)
        } else {
            (q, "1")
        };
        Ok(Self {
            literal: (anchor != q).then(|| q.to_ascii_lowercase()),
            source: Some(FTS),
            hit_filter: filter,
            term: Some(format!("\"{}\"", anchor.replace('"', "\"\""))),
            ..scan
        })
    }

    // For a selective anchor, intersect its sorted postings with each
    // session's ID range. Once the hit page is full, one verified candidate
    // suffices for the remaining session summaries. Bound speculative work,
    // falling back to the general SQL plan on skew or tied start times.
    fn bounded_page(&self) -> Result<Option<ArchivePage>> {
        let Some(needle) = self.literal.as_deref() else {
            return Ok(None);
        };
        // Newest sessions can be at either end after importing an archive.
        // Complementing signed IDs reverses order without overflowing at MIN.
        let mut direction = self.conn.prepare_cached(
            "SELECT coalesce((
                SELECT first_segment FROM sessions ORDER BY started_at DESC,id LIMIT 1
             ) > (SELECT max(id)/2 FROM segments), 0)",
        )?;
        let reverse = direction.query_row([], |r| r.get::<_, bool>(0))?;
        let key = |id: i64| if reverse { !id } else { id };
        let order = if reverse { "DESC" } else { "ASC" };
        let mut postings = self.conn.prepare_cached(&format!(
            "SELECT rowid FROM segments_fts WHERE segments_fts MATCH ?1 ORDER BY rowid {order}"
        ))?;
        let mut stream = postings.query([&self.term])?;
        let mut advance = || stream.next()?.map(|r| r.get(0).map(key)).transpose();
        // The next session may use an earlier or overlapping ID range.
        // Retain only a bounded prefix and read on demand up to its upper bound.
        const BUDGET: usize = 8192;
        let mut ids = Vec::with_capacity(512);
        let mut next = advance()?;
        if next.is_none() {
            return Ok(None);
        }
        let mut sessions = Vec::with_capacity(200);
        let mut hits = Vec::with_capacity(200);
        let mut scan = self.conn.prepare_cached(&format!(
            r"SELECT {SUMMARY_FIELDS},first_segment,last_segment
             FROM sessions ORDER BY started_at DESC,id"
        ))?;
        // Once 200 hits are visible only membership is needed.
        let mut details = self.conn.prepare_cached(
            "SELECT session_id,text,start_ms,end_ms,is_bookmarked FROM segments WHERE id=?1",
        )?;
        // Anchors use only characters whose LIKE comparison folds ASCII.
        // Defer the title check until no segment has matched this session.
        let matches =
            |text: &str| text.contains(needle) || text.to_ascii_lowercase().contains(needle);
        let mut rows = scan.query([])?;
        let mut last = None;
        let mut budget = BUDGET;
        while let Some(s) = rows.next()? {
            if budget == 0 {
                return Ok(None);
            }
            budget -= 1;
            let started = s.get::<_, i64>(8)?;
            if last.replace(started) == Some(started) {
                return Ok(None);
            }
            if hits.len() >= 200 && sessions.len() >= 200 {
                break;
            }
            let title = s.get_ref(1)?.as_str()?;
            if title.contains('\0') {
                return Ok(None);
            }
            let mut matched = false;
            let before = hits.len();
            if let Some(lo) = s.get::<_, Option<i64>>(13)? {
                let hi = s.get::<_, i64>(14)?;
                let (lo, hi) = if reverse { (!hi, !lo) } else { (lo, hi) };
                // Usually sessions occupy disjoint ranges in scan order.
                let prior = if ids.last().is_none_or(|&id| id < lo) {
                    ids.len()
                } else {
                    0
                };
                while let Some(id) = next.filter(|&id| id <= hi) {
                    ids.push(id);
                    if ids.len() > BUDGET {
                        return Ok(None);
                    }
                    next = advance()?;
                }
                let range = &ids[prior..];
                let range = &range[..range.partition_point(|&id| id <= hi)];
                let range = &range[range.partition_point(|&id| id < lo)..];
                if range.len() > budget || (before < 200 && range.len() > 512) {
                    return Ok(None);
                }
                budget -= range.len();
                let owner = s.get_ref(0)?.as_str()?;
                for id in range.iter().copied().map(key) {
                    if before >= 200 && (matched || sessions.len() >= 200) {
                        break;
                    }
                    details.raw_bind_parameter(1, id)?;
                    let mut found = details.raw_query();
                    let Some(r) = found.next()? else {
                        continue;
                    };
                    if r.get_ref(0)?.as_bytes()? != owner.as_bytes() {
                        continue;
                    }
                    let original = r.get_ref(1)?.as_str()?;
                    // Simple queries fold ASCII. Let the SQL plan handle
                    // embedded NUL and the two extra folds of the tokenizer.
                    if original.contains('\0') {
                        return Ok(None);
                    }
                    if !matches(original) {
                        if original.contains(['K', 'ſ']) {
                            return Ok(None);
                        }
                        continue;
                    }
                    matched = true;
                    if before < 200 {
                        hits.push(SearchHitDto {
                            session_id: owner.to_owned(),
                            session_title: title.to_owned(),
                            segment_id: id,
                            text: original.to_owned(),
                            start_ms: r.get(2)?,
                            end_ms: r.get(3)?,
                            is_bookmarked: r.get(4)?,
                        });
                    }
                }
            }
            if sessions.len() < 200 && (matched || matches(title)) {
                sessions.push(map_session_summary(s)?);
            }
            hits[before..].sort_unstable_by_key(|h| (h.start_ms, h.segment_id));
            hits.truncate(200);
        }
        Ok(Some(ArchivePage { sessions, hits }))
    }

    fn sessions(&self, limit: u32, offset: u32) -> Result<Vec<SessionSummary>> {
        let filter = self.session_filter;
        let matches = if let Some(source) = self.source {
            format!("id IN (SELECT seg.session_id FROM {source} WHERE {filter})")
        } else {
            format!(
                "EXISTS (SELECT 1 FROM segments seg WHERE seg.session_id = sessions.id AND {filter})"
            )
        };
        let sql = format!(
            r"SELECT {SUMMARY_FIELDS} FROM sessions WHERE title LIKE ?1 ESCAPE '\' OR {matches}
                            ORDER BY started_at DESC, id LIMIT ?3 OFFSET ?4"
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        Ok(stmt
            .query_map(
                params![self.pattern, self.term, limit, offset],
                map_session_summary,
            )?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn hits(&self, session_id: Option<&str>) -> Result<Vec<SearchHitDto>> {
        let filter = self.hit_filter;
        // For common phrases walk sessions newest-first and stop after the first
        // 200 hits, instead of sorting the complete posting list.
        let source = match self.source {
            Some(table) => format!("{table} JOIN sessions s"),
            None => "sessions s CROSS JOIN segments seg".into(),
        };
        let sql = format!(
            "SELECT seg.session_id, s.title, seg.id, seg.start_ms, seg.end_ms, seg.text, seg.is_bookmarked
             FROM {source} ON s.id = seg.session_id
             WHERE {filter} AND (?3 IS NULL OR seg.session_id = ?3)
             ORDER BY s.started_at DESC, seg.start_ms ASC, seg.id LIMIT 200"
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(params![self.pattern, self.term, session_id], map_search_hit)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

fn simple_char(c: char) -> bool {
    c.is_ascii() || matches!(c, '\u{3000}'..='\u{9fff}' | '\u{1f000}'..='\u{1faff}')
}

fn like_pattern(input: &str) -> String {
    let escaped = input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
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
    Ok(SegmentDto {
        id: row.get(0)?,
        session_id: row.get(1)?,
        start_ms: row.get(2)?,
        end_ms: row.get(3)?,
        text: row.get(4)?,
        speaker: row.get(5)?,
        is_final: row.get(6)?,
        is_bookmarked: row.get(7)?,
        created_at: row.get(8)?,
    })
}

fn map_search_hit(row: &rusqlite::Row<'_>) -> rusqlite::Result<SearchHitDto> {
    Ok(SearchHitDto {
        session_id: row.get(0)?,
        session_title: row.get(1)?,
        segment_id: row.get(2)?,
        start_ms: row.get(3)?,
        end_ms: row.get(4)?,
        text: row.get(5)?,
        is_bookmarked: row.get(6)?,
    })
}

#[cfg(test)]
mod properties;
