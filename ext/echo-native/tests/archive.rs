//! Model-based regressions for archive mutations, FTS cleanup and old databases.
use echo_native::db::Database;
use proptest::prelude::*;

mod support;
use rusqlite::Connection;

fn session(db: &Database, id: &str, started: i64) {
    db.create_session(
        id,
        id,
        "mic",
        "completed",
        "FLAC",
        "local",
        "test.flac",
        started,
    )
    .unwrap();
}

proptest! {
    #![proptest_config(support::cases(48))]

    #[test]
    fn segment_operations_match_a_sorted_list(
        actions in prop::collection::vec((0u8..7, any::<u16>(), any::<bool>()), 1..55),
    ) {
        let root = tempfile::tempdir().unwrap();
        let mut db = Database::open(root.path()).unwrap();
        session(&db, "one", 10);
        session(&db, "two", 20);
        let mut rows = Vec::<(i64, i64, bool)>::new();
        let other = db
            .insert_segment("two", 0, 100, "保留项", None, true, true)
            .unwrap();
        for (op, arg, mark) in actions {
            let start = i64::from(arg % 8);
            let index = usize::from(arg) % rows.len().max(1);
            match op {
                0..=2 => {
                    let item = db
                        .insert_segment("one", start, start - 1, "查找项", None, true, mark)
                        .unwrap();
                    prop_assert_eq!(item.end_ms, start);
                    rows.push((start, item.id, mark));
                    rows.sort_unstable();
                }
                3 if !rows.is_empty() => {
                    let (_, id, _) = rows.remove(index);
                    prop_assert_eq!(db.delete_segment(id).unwrap(), Some("one".to_owned()));
                    prop_assert_eq!(db.delete_segment(id).unwrap(), None);
                }
                4 if !rows.is_empty() => {
                    let (_, id, flag) = &mut rows[index];
                    *flag = !*flag;
                    prop_assert_eq!(db.toggle_bookmark(*id).unwrap(), *flag);
                }
                5 => {
                    let expected = rows.last_mut().map(|(_, id, flag)| {
                        *flag = true;
                        *id
                    });
                    prop_assert_eq!(db.bookmark_latest("one").unwrap(), expected);
                }
                6 => {
                    db.rebuild_fts_index().unwrap();
                    db = Database::open(root.path()).unwrap();
                }
                _ => {}
            }
            let summary = db.get_session("one").unwrap().unwrap();
            prop_assert_eq!(summary.segment_count as usize, rows.len());
            prop_assert_eq!(
                summary.bookmark_count as usize,
                rows.iter().filter(|r| r.2).count()
            );
            let hits = db.search_segments("查找项", None).unwrap();
            prop_assert!(
                hits.iter()
                    .map(|h| (h.start_ms, h.segment_id, h.is_bookmarked))
                    .eq(rows.iter().copied())
            );
            prop_assert_eq!(
                db.list_sessions(Some("查找项"), 1, 0).unwrap().len(),
                usize::from(!rows.is_empty())
            );
        }
        db.delete_session("one").unwrap();
        prop_assert!(db.get_session_segments("one").unwrap().is_empty());
        prop_assert!(db.search_segments("查找项", None).unwrap().is_empty());
        prop_assert_eq!(db.get_session_segments("two").unwrap(), vec![other]);
    }

    #[test]
    fn short_queries_cover_all_positions_and_survive_revisions(
        sample in prop::collection::vec("[aAbB中文%_\"\\\\.😀Éé]{1,17}", 1..12),
        seed in any::<usize>(),
    ) {
        let root = tempfile::tempdir().unwrap();
        let db = Database::open(root.path()).unwrap();
        let conn = Connection::open(root.path().join("echo.db")).unwrap();
        session(&db, "one", 1);
        session(&db, "two", 2);
        let mut items = vec![];
        for (i, text) in sample.iter().enumerate() {
            let id = if i % 2 == 0 { "one" } else { "two" };
            let seg = db
                .insert_segment(id, 0, 1, "旧的文字", None, true, false)
                .unwrap();
            conn.execute(
                "UPDATE segments SET text=?1 WHERE id=?2",
                rusqlite::params![text, seg.id],
            )
            .unwrap();
            items.push((id, seg.id, text.to_ascii_lowercase()));
        }
        items.sort();
        items.sort_by_key(|row| std::cmp::Reverse(row.0));
        let original = &sample[seed % sample.len()];
        for start in 0..original.chars().count() {
            for n in 1..=2 {
                let query: String = original.chars().skip(start).take(n).collect();
                let want = items
                    .iter()
                    .filter(|row| row.2.contains(&query.to_ascii_lowercase()))
                    .collect::<Vec<_>>();
                let hits = db.search_segments(&query, None).unwrap();
                prop_assert!(
                    hits.iter()
                        .map(|h| h.segment_id)
                        .eq(want.iter().map(|r| r.1)),
                    "query {:?}",
                    query
                );
                let scoped = db.search_segments(&query, Some("one")).unwrap();
                prop_assert!(
                    scoped
                        .iter()
                        .map(|h| h.segment_id)
                        .eq(want.iter().filter(|r| r.0 == "one").map(|r| r.1))
                );
                let summaries = db.list_sessions(Some(&query), 200, 0).unwrap();
                prop_assert!(
                    summaries.iter().map(|s| s.id.as_str()).eq(["two", "one"]
                        .into_iter()
                        .filter(|id| want.iter().any(|r| r.0 == *id)))
                );
            }
        }
        prop_assert!(db.search_segments("旧的文字", None).unwrap().is_empty());
    }

    #[test]
    fn adaptive_search_agrees_with_an_unpadded_phrase_index(
        prefix in prop::sample::select(vec!["echo", "转写测试", "𠀀 éé", "s_k", "SKS", "😀%\"", "xy\\z"]),
        suffix in prop::sample::select(vec![" 300", " 35", " Kelvin", "😀字幕", "\\%s", "keep"]),
        reverse in any::<bool>(), stride in 1usize..32, gap in 0usize..4
    ) {
        let root = tempfile::tempdir().unwrap();
        let db = Database::open(root.path()).unwrap();
        let conn = Connection::open(root.path().join("echo.db")).unwrap();
        session(&db, "one", 1);
        session(&db, "two", 1);
        let query = format!("{prefix}{suffix}");
        for n in 0..75 {
            let text = if n % stride == 0 {
                if n % 2 == 0 { query.clone() }
                else { query.to_ascii_lowercase().replace('s', "ſ").replace('k', "K") }
            } else if n % 5 == 0 { format!("{prefix}---{suffix}") }
            else if reverse { format!("other{suffix}") }
            else { format!("{prefix}other") };
            let session_id = if n%2 == 0 { "one" } else { "two" };
            let row = db.insert_segment(session_id, (n % 7) as i64, 8, &text, None, true, false).unwrap();
            if gap > 0 && n % 7 == gap {
                db.delete_segment(row.id).unwrap();
            }
        }
        // Compare against the original, independent, unpadded MATCH expression
        // even when the production query selected an anchor or early exit.
        conn.execute_batch("CREATE VIRTUAL TABLE plain USING fts5(text, tokenize='trigram');
                            INSERT INTO plain(rowid, text) SELECT id,text FROM segments;").unwrap();
        let mut stmt = conn.prepare("SELECT seg.id FROM plain JOIN segments seg ON seg.id=plain.rowid
            WHERE plain MATCH ?1 AND (?2 IS NULL OR seg.session_id=?2)
            ORDER BY seg.start_ms, seg.id LIMIT 200").unwrap();
        for scope in [None, Some("one"), Some("two")] {
            let expected = stmt.query_map(rusqlite::params![format!("\"{}\"",query.replace('"', "\"\"")),scope],
                |r|r.get::<_,i64>(0)).unwrap().collect::<Result<Vec<_>,_>>().unwrap();
            let actual = db.search_segments(&query,scope).unwrap();
            prop_assert!(actual.iter().map(|h|h.segment_id).eq(expected), "{query:?} {scope:?}");
        }
        let mut stmt = conn.prepare("SELECT id FROM sessions WHERE EXISTS(
            SELECT 1 FROM segments seg WHERE seg.session_id=sessions.id AND instr(lower(seg.text), lower(?1))
            ) ORDER BY id").unwrap();
        let expected = stmt.query_map([&query], |r| r.get::<_,String>(0)).unwrap().collect::<Result<Vec<_>,_>>().unwrap();
        let listed = db.list_sessions(Some(&query),200,0).unwrap();
        let combined = db.search_archive(&query).unwrap();
        prop_assert_eq!(combined.hits, db.search_segments(&query,None).unwrap());
        prop_assert_eq!(combined.sessions, &listed[..]);
        prop_assert!(listed.into_iter().map(|s|s.id).eq(expected), "{query:?}");
    }


    #[test]
    fn title_only_matches_obey_literal_like_under_a_sparse_anchor(
        suffix in "[aAzZ_\\\\%😀字]{3,10}", nul in any::<bool>(), reverse in any::<bool>(),
    ) {
        let root = tempfile::tempdir().unwrap();
        let db = Database::open(root.path()).unwrap();
        let conn = Connection::open(root.path().join("echo.db")).unwrap();
        let q = format!("log {suffix}");
        let prefix = if nul { "hidden\0" } else { "visible " };
        for (i, title) in [
            format!("【{}】", q.to_ascii_uppercase()),
            format!("{prefix}{q}"),
            "log unrelated".into(),
            q.replace(['_', '%'], "x"),
        ].iter().enumerate() {
            let id = i.to_string();
            session(&db, &id, if reverse { -(i as i64) } else { i as i64 });
            db.rename_session(&id, title).unwrap();
        }
        conn.execute(
            "WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<100)
             INSERT INTO segments(session_id,start_ms,end_ms,text,created_at)
             SELECT '2',n,n+1,CASE WHEN n=45 THEN ?1 ELSE 'log unrelated' END,n FROM seq",
            [&q]).unwrap();
        let page = db.search_archive(&q).unwrap();
        prop_assert_eq!(page.sessions, db.list_sessions(Some(&q),200,0).unwrap());
        prop_assert_eq!(page.hits.len(),1);
        prop_assert_eq!(page.hits, db.search_segments(&q,None).unwrap());
    }

    #[test]
    fn first_page_agrees_after_moves_deletes_and_reordered_inserts(
        width in 7..35_i32, mix in any::<bool>(), reverse in any::<bool>(),
        tie in any::<bool>(), seed in 0..17_i32, special in any::<bool>(),
    ) {
        let root=tempfile::tempdir().unwrap();
        let db=Database::open(root.path()).unwrap();
        let conn = Connection::open(root.path().join("echo.db")).unwrap();
        // Sessions can have overlapping ID ranges. Duplicated start times
        // require ordering segments across the whole group of tied sessions.
        conn.execute(
            "WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<257)
             INSERT INTO sessions(id,title,source_type,status,asr_provider,audio_path,started_at)
             SELECT 's'||i,CASE WHEN i%11=0 THEN 'task end' ELSE 'meeting' END,
                 'mixed','completed','local','',CASE WHEN ?1 AND i=257 THEN 256 ELSE i END FROM ids",
             [tie]).unwrap();
        conn.execute(
            "WITH RECURSIVE seq(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM seq WHERE i+1<?1)
             INSERT INTO segments(session_id,start_ms,end_ms,text,is_bookmarked,created_at)
             SELECT s.id,i%3,i%3+1,
               CASE WHEN ?6 AND i=0 AND s.started_at%7=0 THEN 'taſK end'
                    WHEN i=0 AND s.started_at%5=0 THEN 'unrelated end'
                    WHEN i=0 OR (i=?5 AND s.started_at%4=0) THEN 'TaSk END'
                    ELSE 'task start' END,i%2,i FROM sessions s CROSS JOIN seq
             ORDER BY CASE WHEN ?2 THEN i ELSE 0 END, CASE WHEN ?3 THEN -s.started_at ELSE s.started_at END,
               (i+?4)%?1",
             rusqlite::params![width,mix,reverse,seed,seed+1,special]).unwrap();
        for change in [
            "",
            "DELETE FROM segments WHERE id % 13 = 0;
             UPDATE segments SET session_id='s1', is_bookmarked=1 WHERE id % 17 = 0;
             UPDATE segments SET id=id+100000 WHERE id % 31 = 0;",
        ] {
            conn.execute_batch(change).unwrap();
            let q = "task end";
            let page = db.search_archive(q).unwrap();
            prop_assert_eq!(page.hits, db.search_segments(q,None).unwrap());
            prop_assert_eq!(page.sessions, db.list_sessions(Some(q),200,0).unwrap());
            let invalid:i64=conn.query_row(
                "SELECT count(*) FROM segments seg JOIN sessions s ON seg.session_id=s.id
                 WHERE s.first_segment IS NULL OR s.last_segment IS NULL
                    OR seg.id NOT BETWEEN s.first_segment AND s.last_segment",[],|r|r.get(0)).unwrap();
            prop_assert_eq!(invalid,0);
        }
    }

    #[test]
    fn search_is_literal_and_pagination_is_stable(
        keywords in prop::collection::vec("[aAbB中文%_\"\\\\.😀]{1,9}",1..15),
        offset in 0u32..12,
        limit in 0u32..8,
    ) {
        let root = tempfile::tempdir().unwrap();
        let db = Database::open(root.path()).unwrap();
        let mut items = Vec::new();
        for (i, text) in keywords.iter().enumerate() {
            let id = format!("s{i:02}");
            session(&db, &id, 42);
            db.insert_segment(&id, 0, 1, text, None, true, false)
                .unwrap();
            items.push((id, text.to_ascii_lowercase()));
        }
        for q in &keywords {
            let expected = items
                .iter()
                .filter(|(_, t)| t.contains(&q.to_ascii_lowercase()))
                .map(|(id, _)| id)
                .collect::<Vec<_>>();
            let hits = db.search_segments(q, None).unwrap();
            prop_assert!(
                hits.iter()
                    .map(|h| &h.session_id)
                    .eq(expected.iter().copied())
            );
            let page = db.list_sessions(Some(q), limit, offset).unwrap();
            prop_assert!(
                page.iter().map(|s| &s.id).eq(expected
                    .iter()
                    .copied()
                    .skip(offset as usize)
                    .take(limit as usize))
            );
        }
    }
}

#[test]
fn existing_archive_gets_counts_once_and_tracks_changes_from_older_clients() {
    let root = tempfile::tempdir().unwrap();
    let db = Database::open(root.path()).unwrap();
    session(&db, "one", 1);
    session(&db, "two", 2);
    db.insert_segment("one", 0, 42, "old row", None, true, true)
        .unwrap();
    drop(db);
    let conn = Connection::open(root.path().join("echo.db")).unwrap();
    conn.execute_batch(
        "DROP TRIGGER count_insert;
         DROP TRIGGER count_update;
         DROP TRIGGER count_delete;
         ALTER TABLE sessions DROP COLUMN first_segment;
         ALTER TABLE sessions DROP COLUMN last_segment;
         ALTER TABLE sessions DROP COLUMN bookmark_count;
         ALTER TABLE sessions DROP COLUMN segment_count;",
    )
    .unwrap();
    for _ in 0..2 {
        let db = Database::open(root.path()).unwrap();
        let one = db.get_session("one").unwrap().unwrap();
        assert_eq!((one.segment_count, one.bookmark_count), (1, 1));
        assert_eq!(db.get_session("two").unwrap().unwrap().segment_count, 0);
    }
    conn.execute("UPDATE segments SET session_id='two', is_bookmarked=0", [])
        .unwrap();
    let db = Database::open(root.path()).unwrap();
    let page = db.list_sessions(None, 2, 0).unwrap();
    assert_eq!((page[0].segment_count, page[0].bookmark_count), (1, 0));
    assert_eq!((page[1].segment_count, page[1].bookmark_count), (0, 0));
    assert_eq!(db.search_segments("old row", Some("two")).unwrap().len(), 1);
}

#[test]
fn dense_results_preserve_the_global_hit_limit_and_do_not_truncate_the_sidebar() {
    let root = tempfile::tempdir().unwrap();
    let db = Database::open(root.path()).unwrap();
    for i in 1..=220 {
        let id = format!("s{i}");
        session(&db, &id, i);
        db.insert_segment(&id, 1, 2, "会议记录 regular écho", None, true, false)
            .unwrap();
        db.insert_segment(&id, 0, 1, "会议记录 regular Écho", None, true, false)
            .unwrap();
    }
    for q in ["会", "议记", "会议记录", "ReGULAR", "écho"] {
        let first = db.search_segments(q, None).unwrap();
        let page = db.search_archive(q).unwrap();
        assert_eq!(page.hits, first);
        assert_eq!(page.sessions, db.list_sessions(Some(q), 200, 0).unwrap());
        assert_eq!(first.len(), 200);
        assert_eq!(first[0].session_id, "s220");
        assert_eq!(first[0].start_ms, 0);
        assert_eq!(first[199].session_id, "s121");
        assert_eq!(db.search_segments(q, Some("s1")).unwrap().len(), 2);
        let last = db.list_sessions(Some(q), 200, 200).unwrap();
        assert_eq!(last.len(), 20);
        assert_eq!(last[19].id, "s1");
    }
    // Trigram MATCH is Unicode aware. Original SQLite LIKE folds only ASCII.
    assert_eq!(db.search_segments("écho", None).unwrap().len(), 200);
    db.insert_segment("s1", 3, 4, "ÉCHO", None, true, false)
        .unwrap();
    assert_eq!(db.search_segments("écho", Some("s1")).unwrap().len(), 3);
    session(&db, "capital", 221);
    db.insert_segment("capital", 0, 1, "Écho", None, true, false)
        .unwrap();
    assert_eq!(db.list_sessions(Some("écho"), 1, 0).unwrap()[0].id, "s220");
    assert_eq!(
        db.search_segments("écho", None).unwrap()[0].session_id,
        "capital"
    );
}

#[test]
fn upgrade_of_an_unpadded_index_rolls_back_as_a_unit_and_rebuilds_from_original_text() {
    let root = tempfile::tempdir().unwrap();
    let db = Database::open(root.path()).unwrap();
    session(&db, "first", 1);
    let line = db
        .insert_segment("first", 1, 2, "室内 A b \"碑", None, true, true)
        .unwrap();
    drop(db);
    let dbfile = root.path().join("echo.db");
    let conn = Connection::open(&dbfile).unwrap();
    // Recreate the baseline index. A name collision fails after the attempted
    // upgrade has started replacing derived objects in the write transaction.
    conn.execute_batch(
        "DROP TRIGGER segments_ai;
         DROP TRIGGER segments_ad;
         DROP TRIGGER segments_au;
         DROP TABLE segments_fts;
         DROP VIEW searchable_segments;
         DROP TRIGGER count_insert;
         DROP TRIGGER count_update;
         DROP TRIGGER count_delete;
         ALTER TABLE sessions DROP COLUMN first_segment;
         ALTER TABLE sessions DROP COLUMN last_segment;
         ALTER TABLE sessions DROP COLUMN bookmark_count;
         ALTER TABLE sessions DROP COLUMN segment_count;
         CREATE VIRTUAL TABLE segments_fts USING fts5(
             text, content='segments', content_rowid='id', tokenize='trigram'
         );
         INSERT INTO segments_fts(segments_fts) VALUES('rebuild');
         CREATE TRIGGER segments_ai AFTER INSERT ON segments BEGIN
             INSERT INTO segments_fts(rowid, text) VALUES (new.id, new.text);
         END;
         CREATE TRIGGER segments_ad AFTER DELETE ON segments BEGIN
             INSERT INTO segments_fts(segments_fts, rowid, text) VALUES('delete', old.id, old.text);
         END;
         CREATE TRIGGER segments_au AFTER UPDATE OF text ON segments BEGIN
             INSERT INTO segments_fts(segments_fts, rowid, text) VALUES('delete', old.id, old.text);
             INSERT INTO segments_fts(rowid, text) VALUES(new.id, new.text);
         END;
         CREATE TABLE searchable_segments(dummy);",
    )
    .unwrap();
    let error = Database::open(root.path())
        .err()
        .expect("upgrade must fail");
    assert!(error.to_string().contains("searchable_segments"), "{error}");
    assert!(
        !conn
            .column_exists(None, "sessions", "segment_count")
            .unwrap()
    );
    let id: i64 = conn
        .query_row(
            "SELECT rowid FROM segments_fts WHERE segments_fts MATCH '\"A b\"'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(id, line.id);
    conn.execute_batch("DROP TABLE searchable_segments")
        .unwrap();
    let db = Database::open(root.path()).unwrap();
    for _ in 0..2 {
        conn.execute(
            "INSERT INTO segments_fts(segments_fts, rank) VALUES('integrity-check', 1)",
            [],
        )
        .unwrap();
        for q in ["碑", "\"碑", "a B", " 室内 A b \"碑  "] {
            let hits = db.search_segments(q, None).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].text, line.text);
            assert_eq!(hits[0].segment_id, line.id);
            let first = db.list_sessions(Some(q), 1, 0).unwrap();
            assert_eq!((first[0].segment_count, first[0].bookmark_count), (1, 1));
        }
        db.rebuild_fts_index().unwrap();
    }
    assert_eq!(db.get_session_segments("first").unwrap(), [line]);
}

#[test]
fn a_phrase_missed_by_every_sample_still_fills_the_page() {
    // The 19 strata have width 38, so every sampled rowid is odd.
    let root = tempfile::tempdir().unwrap();
    let db = Database::open(root.path()).unwrap();
    session(&db, "one", 1);
    let conn = Connection::open(root.path().join("echo.db")).unwrap();
    conn.execute_batch(
        "WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<723)
         INSERT INTO segments(id,session_id,start_ms,end_ms,text,created_at)
         SELECT n,'one',n,n+1,CASE n%2 WHEN 0 THEN 'task end' ELSE 'task open' END,n FROM seq;",
    )
    .unwrap();
    let page = db.search_archive("task end").unwrap();
    assert_eq!(page.sessions.len(), 1);
    assert!(
        page.hits
            .iter()
            .map(|h| h.segment_id)
            .eq((1..=200).map(|n| n * 2))
    );
}

#[test]
fn archive_pages_observe_one_snapshot_under_concurrent_inserts() {
    let root = tempfile::tempdir().unwrap();
    let db = Database::open(root.path()).unwrap();
    session(&db, "live", 1);
    let writer = Database::open(root.path()).unwrap();
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            start.wait();
            for n in 0..200 {
                writer
                    .insert_segment("live", n, n + 1, "live 会议记录", None, true, n % 2 == 0)
                    .unwrap();
            }
        });
        start.wait();
        for i in 0..200 {
            let page = db
                .search_archive(if i % 2 == 0 { "live" } else { "会议记录" })
                .unwrap();
            let count = page.hits.len();
            if let Some(session) = page.sessions.first() {
                assert_eq!(session.segment_count as usize, count);
                assert_eq!(session.bookmark_count as usize, count.div_ceil(2));
            } else {
                assert_eq!(count, 0);
            }
        }
    });
    assert_eq!(db.search_archive("  live  ").unwrap().hits.len(), 200);
    let page = db.search_archive(" ").unwrap();
    assert!(page.hits.is_empty());
    assert_eq!(page.sessions.len(), 1);
}
