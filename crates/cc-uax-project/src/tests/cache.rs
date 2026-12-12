use super::common::temp_project;
use crate::cache::{CacheEntry, CachedParse, ProjectCache, UNKNOWN_MTIME};
use crate::{CachePathPolicy, ProjectLayout};
use std::collections::HashMap;

fn cache_entry(mtime: i64, size: i64, references: &[&str]) -> CacheEntry {
    CacheEntry {
        mtime,
        size,
        parse: CachedParse::Ok,
        references: references.iter().map(|value| value.to_string()).collect(),
        owned_sublevels: Vec::new(),
        editor_only_references: Vec::new(),
        analysis: None,
        reason: None,
    }
}

#[test]
fn unknown_mtime_is_never_fresh() {
    // A file whose mtime cannot be read must never satisfy the freshness check,
    // so it is re-parsed rather than reused from a possibly stale cache row.
    assert!(!cache_entry(UNKNOWN_MTIME, 10, &[]).is_fresh(UNKNOWN_MTIME, 10));
    let normal = cache_entry(5, 10, &[]);
    assert!(!normal.is_fresh(UNKNOWN_MTIME, 10));
    assert!(normal.is_fresh(5, 10));
}

#[test]
fn incremental_store_upserts_changes_and_deletes_removed_entries() {
    let root = temp_project("cache_store");
    let path = root.join("cache/index.sqlite");

    {
        let mut cache = ProjectCache::open(&path).unwrap();
        let mut current = HashMap::new();
        current.insert("A".to_string(), cache_entry(1, 10, &["/Game/X"]));
        current.insert("B".to_string(), cache_entry(2, 20, &[]));
        assert!(cache.store(current.clone()).unwrap());
        assert!(!cache.store(current).unwrap());
    }

    {
        let mut cache = ProjectCache::open(&path).unwrap();
        assert!(cache.lookup("A", 1, 10).is_some());
        assert!(cache.lookup("B", 2, 20).is_some());
        // Change A's stamp, drop B, add C.
        let mut current = HashMap::new();
        current.insert("A".to_string(), cache_entry(3, 11, &["/Game/Y"]));
        current.insert("C".to_string(), cache_entry(4, 40, &[]));
        assert!(cache.store(current).unwrap());
    }

    let cache = ProjectCache::open(&path).unwrap();
    assert!(cache.lookup("A", 1, 10).is_none());
    assert!(cache.lookup("A", 3, 11).is_some());
    assert!(cache.lookup("B", 2, 20).is_none());
    assert!(cache.lookup("C", 4, 40).is_some());
    drop(cache);

    std::fs::remove_dir_all(root).unwrap();
}

// A tool upgrade can change decoded analysis for an unchanged file (same
// mtime/size), so a cache written by a different tool version must be dropped.
#[test]
fn cache_is_invalidated_when_the_tool_version_changes() {
    let root = temp_project("cache_toolver");
    let path = root.join("cache/index.sqlite");

    {
        let mut cache = ProjectCache::open(&path).unwrap();
        let mut current = HashMap::new();
        current.insert("A".to_string(), cache_entry(1, 10, &["/Game/X"]));
        assert!(cache.store(current).unwrap());
    }

    // Simulate a cache produced by an older binary with different decoders.
    {
        let connection = rusqlite::Connection::open(&path).unwrap();
        connection
            .execute(
                "INSERT OR REPLACE INTO cache_meta (key, value) VALUES ('tool_version', '0.0.0-old')",
                [],
            )
            .unwrap();
    }

    // Re-opening with the current tool version drops the stale analysis rows.
    let cache = ProjectCache::open(&path).unwrap();
    assert!(cache.lookup("A", 1, 10).is_none());
    assert!(cache.reset_reason().is_some());
    drop(cache);

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn stale_cache_writer_cannot_publish_after_identity_changes() {
    let root = temp_project("cache_identity_race");
    let path = root.join("index.sqlite");
    let mut old = ProjectCache::open(&path).unwrap();
    old.store(HashMap::from([(
        "A".to_owned(),
        cache_entry(1, 10, &["/Game/Old"]),
    )]))
    .unwrap();
    let mut newer = rusqlite::Connection::open(&path).unwrap();
    let transaction = newer.transaction().unwrap();
    transaction
        .execute(
            "UPDATE cache_meta SET value = 'next-analysis' WHERE key = 'tool_version'",
            [],
        )
        .unwrap();
    transaction
        .execute(
            "UPDATE package_refs SET refs = '/Game/New' WHERE file_path = 'A'",
            [],
        )
        .unwrap();
    transaction.commit().unwrap();

    let result = old.store(HashMap::from([(
        "A".to_owned(),
        cache_entry(1, 10, &["/Game/Stale"]),
    )]));
    assert!(
        result.is_err(),
        "an obsolete writer must not overwrite the newer analysis"
    );
    let (identity, references): (String, String) = newer.query_row(
        "SELECT cache_meta.value, package_refs.refs FROM cache_meta, package_refs WHERE cache_meta.key = 'tool_version' AND package_refs.file_path = 'A'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert_eq!(identity, "next-analysis");
    assert_eq!(references, "/Game/New");
    drop(old);
    drop(newer);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn failed_cache_identity_reset_rolls_back_schema_and_rows() {
    let root = temp_project("cache_initialization_rollback");
    let path = root.join("index.sqlite");
    {
        let mut cache = ProjectCache::open(&path).unwrap();
        cache
            .store(HashMap::from([(
                "A".to_owned(),
                cache_entry(1, 10, &["/Game/Keep"]),
            )]))
            .unwrap();
    }
    let connection = rusqlite::Connection::open(&path).unwrap();
    let version: i64 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    connection
        .pragma_update(None, "user_version", version - 1)
        .unwrap();
    connection
        .execute(
            "UPDATE cache_meta SET value = 'previous-analysis' WHERE key = 'tool_version'",
            [],
        )
        .unwrap();
    connection.execute_batch(
        "CREATE TRIGGER reject_identity_update BEFORE INSERT ON cache_meta BEGIN SELECT RAISE(ABORT, 'injected identity write failure'); END;",
    ).unwrap();
    assert!(ProjectCache::open(&path).is_err());
    let unchanged_version: i64 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    let references: String = connection
        .query_row(
            "SELECT refs FROM package_refs WHERE file_path = 'A'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(unchanged_version, version - 1);
    assert_eq!(references, "/Game/Keep");
    drop(connection);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn disabled_and_custom_cache_policies_are_deterministic() {
    let root = temp_project("cache");
    let layout = ProjectLayout::discover(&root).unwrap();
    assert_eq!(CachePathPolicy::default(), CachePathPolicy::System);
    assert_eq!(CachePathPolicy::Disabled.resolve(&layout).unwrap(), None);

    let custom = root.join("cache/custom.sqlite");
    let first = CachePathPolicy::CustomFile(custom.clone())
        .resolve(&layout)
        .unwrap()
        .unwrap();
    let second = CachePathPolicy::CustomFile(custom.clone())
        .resolve(&layout)
        .unwrap()
        .unwrap();
    assert_eq!(first, second);
    assert_eq!(first, custom);

    let system = CachePathPolicy::System.resolve(&layout).unwrap().unwrap();
    assert!(!system.starts_with(layout.project_root()));
    assert_eq!(system.file_name().unwrap(), "project-index.sqlite");

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn editor_only_references_survive_a_cache_round_trip() {
    let root = temp_project("cache_editor_only");
    let path = root.join("cache/index.sqlite");
    let mut entry = cache_entry(1, 10, &["/Game/Runtime", "/Game/Tool"]);
    entry.editor_only_references = vec!["/Game/Tool".to_string()];
    {
        let mut cache = ProjectCache::open(&path).unwrap();
        let current = HashMap::from([("A".to_string(), entry.clone())]);
        assert!(cache.store(current).unwrap());
    }

    let cache = ProjectCache::open(&path).unwrap();

    assert_eq!(
        cache.lookup("A", 1, 10).unwrap().editor_only_references,
        ["/Game/Tool"]
    );
    drop(cache);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn foreign_databases_are_untouched_even_with_matching_version_or_table_name() {
    let root = temp_project("foreign_cache");
    for version in [0, 5, 42] {
        let path = root.join(format!("foreign-{version}.sqlite"));
        let connection = rusqlite::Connection::open(&path).unwrap();
        connection
            .pragma_update(None, "user_version", version)
            .unwrap();
        connection.execute_batch("CREATE TABLE package_refs (data TEXT); INSERT INTO package_refs VALUES ('preserve');").unwrap();
        drop(connection);
        let bytes = std::fs::read(&path).unwrap();
        assert!(ProjectCache::open(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let side = path.with_extension("sqlite-wal");
        std::fs::write(&side, b"keep").unwrap();
        assert!(ProjectCache::open(&path).is_err());
        assert_eq!(std::fs::read(&side).unwrap(), b"keep");
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
    let path = root.join("foreign.sqlite");
    std::fs::write(&path, b"unrelated bytes").unwrap();
    assert!(ProjectCache::open(&path).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"unrelated bytes");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn unmarked_cache_requires_complete_schema_and_decoder_identity() {
    let root = temp_project("legacy_cache");
    let path = root.join("cache.sqlite");
    std::fs::write(&path, []).unwrap();
    let mut cache = ProjectCache::open(&path).unwrap();
    cache
        .store(HashMap::from([("A".to_owned(), cache_entry(1, 10, &[]))]))
        .unwrap();
    drop(cache);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.pragma_update(None, "application_id", 0).unwrap();
    drop(db);
    let cache = ProjectCache::open(&path).unwrap();
    assert!(cache.lookup("A", 1, 10).is_some());
    drop(cache);
    let db = rusqlite::Connection::open(&path).unwrap();
    let owner: i64 = db
        .pragma_query_value(None, "application_id", |r| r.get(0))
        .unwrap();
    assert_ne!(owner, 0);
    db.pragma_update(None, "application_id", 0).unwrap();
    db.execute("UPDATE cache_meta SET value = 'another tool'", [])
        .unwrap();
    drop(db);
    let before = std::fs::read(&path).unwrap();
    assert!(ProjectCache::open(&path).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn concurrent_initialization_allows_one_writer_to_finish_its_journal() {
    let root = temp_project("parallel_cache");
    let path = root.join("cache.sqlite");
    let barrier = std::sync::Barrier::new(6);
    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| {
                barrier.wait();
                let mut cache = ProjectCache::open(&path).unwrap();
                cache
                    .store(HashMap::from([("A".to_owned(), cache_entry(1, 10, &[]))]))
                    .unwrap();
            });
        }
    });
    assert!(
        ProjectCache::open(&path)
            .unwrap()
            .lookup("A", 1, 10)
            .is_some()
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_recognized_cache_does_not_claim_unrelated_sidecars() {
    let root = temp_project("foreign_sidecar");
    let path = root.join("db");
    drop(ProjectCache::open(&path).unwrap());
    let before = std::fs::read(&path).unwrap();
    for name in ["db-wal", "db-shm", "db-journal"] {
        let other = root.join(name);
        std::fs::write(&other, b"not a SQLite journal").unwrap();
        assert!(ProjectCache::open(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(std::fs::read(&other).unwrap(), b"not a SQLite journal");
        std::fs::remove_file(other).unwrap();
    }
    std::fs::remove_dir_all(root).unwrap();
}
