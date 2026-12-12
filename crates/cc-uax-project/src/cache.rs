use crate::{AssetAnalysisSummary, ProjectLayout};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use std::collections::HashMap;
use std::env;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const CACHE_NAMESPACE: &str = "cc-uax/projects";
// A fixed name (no embedded version) so a `user_version`/`tool_version` mismatch
// on the same file actually triggers the in-place reset, instead of silently
// orphaning a version-named file on every schema change.
const CACHE_FILE_NAME: &str = "project-index.sqlite";
const CACHE_SCHEMA_VERSION: i64 = 5;
const META_SQL: &str = "CREATE TABLE IF NOT EXISTS cache_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
)";
const REFS_SQL: &str = "CREATE TABLE IF NOT EXISTS package_refs (
    file_path   TEXT PRIMARY KEY,
    mtime       INTEGER NOT NULL,
    size        INTEGER NOT NULL,
    parse       INTEGER NOT NULL,
    refs        TEXT NOT NULL,
    owned_sublevels TEXT NOT NULL,
    editor_only_refs TEXT NOT NULL,
    analysis    TEXT,
    reason      TEXT
)";
/// How long a scan waits for another process's write transaction on the same
/// cache file before treating the lock as a cache failure.
const CACHE_BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
/// Cached analysis is only valid for the decoder that produced it: a change to
/// either can alter decoded values without touching a file's mtime or size.
///
/// The crate version alone is not enough. During development the version stays
/// put across decoder fixes, so a warm cache replayed pre-fix summaries for every
/// unchanged file — which is exactly when the cache is most misleading. Binding to
/// the analysis and report schema versions as well means any change to what a
/// report means discards the cache, and a decoder change that also bumps a schema
/// is covered automatically.
fn cache_identity() -> String {
    format!(
        "{}/asset-{}/project-{}",
        env!("CARGO_PKG_VERSION"),
        cc_uax_core::ASSET_ANALYSIS_SCHEMA_VERSION,
        crate::PROJECT_INDEX_SCHEMA_VERSION,
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum CachePathPolicy {
    Disabled,
    #[default]
    System,
    CustomFile(PathBuf),
}

impl CachePathPolicy {
    pub fn resolve(&self, project: &ProjectLayout) -> Result<Option<PathBuf>, CachePathError> {
        match self {
            Self::Disabled => Ok(None),
            Self::CustomFile(path) => Ok(Some(path.clone())),
            Self::System => {
                let root = system_cache_root()?.join(CACHE_NAMESPACE);
                let project_key = project_cache_key(project.project_root());
                Ok(Some(root.join(project_key).join(CACHE_FILE_NAME)))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachePathError {
    message: String,
}

impl fmt::Display for CachePathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CachePathError {}

/// What the last parse of a cached file produced. A warm run must replay the
/// same classification it recorded, so an out-of-scope package stays
/// `unsupported` evidence instead of turning into a scan failure on cache hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CachedParse {
    /// The package parsed; `references`, `owned_sublevels`, and `analysis` apply.
    Ok,
    /// The package is readable but deliberately out of scope; `reason` explains why.
    Unsupported,
    /// The package could not be read; `reason` carries the parse error.
    Failed,
}

impl CachedParse {
    fn to_column(self) -> i64 {
        match self {
            Self::Failed => 0,
            Self::Ok => 1,
            Self::Unsupported => 2,
        }
    }

    fn from_column(value: i64) -> Self {
        match value {
            1 => Self::Ok,
            2 => Self::Unsupported,
            _ => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CacheEntry {
    pub(crate) mtime: i64,
    pub(crate) size: i64,
    pub(crate) parse: CachedParse,
    pub(crate) references: Vec<String>,
    pub(crate) owned_sublevels: Vec<String>,
    /// The editor-only subset of `references`.
    pub(crate) editor_only_references: Vec<String>,
    pub(crate) analysis: Option<Arc<AssetAnalysisSummary>>,
    /// Message for a non-`Ok` parse: the scan failure text for `Failed`, or the
    /// out-of-scope explanation for `Unsupported`.
    pub(crate) reason: Option<String>,
}

/// Sentinel mtime used when a file's modification time cannot be read reliably.
/// An entry compared against an unknown mtime is never fresh, forcing a re-parse.
pub(crate) const UNKNOWN_MTIME: i64 = i64::MIN;

impl CacheEntry {
    pub(crate) fn is_fresh(&self, mtime: i64, size: i64) -> bool {
        mtime != UNKNOWN_MTIME
            && self.mtime != UNKNOWN_MTIME
            && self.mtime == mtime
            && self.size == size
    }

    fn unchanged(&self, other: &Self) -> bool {
        self.mtime == other.mtime
            && self.size == other.size
            && self.parse == other.parse
            && self.references == other.references
            && self.owned_sublevels == other.owned_sublevels
            && self.editor_only_references == other.editor_only_references
            && self.reason == other.reason
            && match (&self.analysis, &other.analysis) {
                (Some(left), Some(right)) => Arc::ptr_eq(left, right) || left == right,
                (None, None) => true,
                _ => false,
            }
    }
}

pub(crate) struct ProjectCache {
    connection: Connection,
    loaded: HashMap<String, CacheEntry>,
    reset_reason: Option<String>,
}

// Stored in the SQLite header, independently of table and analysis versions.
const CACHE_APP_ID: i64 = i32::from_be_bytes(*b"UAX1") as i64;
const FOREIGN_CACHE: &str =
    "not a recognized cc-uax cache; choose a new --cache-file or use --no-cache";

fn legacy_schema(connection: &Connection) -> rusqlite::Result<bool> {
    // The last unmarked format has exactly these two user objects and the
    // decoder identity. A table name or user_version alone is not ownership.
    let mut statement = connection
        .prepare("SELECT sql FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*' ORDER BY name")?;
    let mut rows = statement.query([])?;
    for expected in [META_SQL, REFS_SQL] {
        let Some(row) = rows.next()? else {
            return Ok(false);
        };
        let sql: String = row.get(0)?;
        if !sql
            .split_whitespace()
            .eq(expected.replace("IF NOT EXISTS ", "").split_whitespace())
        {
            return Ok(false);
        }
    }
    if rows.next()?.is_some() {
        return Ok(false);
    }
    connection.query_row(
        "SELECT count(*) = 1 AND count(CASE WHEN key='tool_version' AND value GLOB '[0-9]*.[0-9]*.[0-9]*/asset-[0-9]*/project-[0-9]*' THEN 1 END) = 1 FROM cache_meta",
        [],
        |row| row.get(0),
    )
}

fn verified_version(connection: &Connection, allow_empty: bool) -> Result<i64, String> {
    let read = |key| {
        connection
            .pragma_query_value(None, key, |row| row.get::<_, i64>(0))
            .map_err(|error| format!("inspect cache {key}: {error}"))
    };
    let id = read("application_id")?;
    let version = read("user_version")?;
    if id == CACHE_APP_ID && (1..=CACHE_SCHEMA_VERSION).contains(&version) {
        return Ok(version);
    }
    if id == 0
        && allow_empty
        && version == 0
        && connection
            .query_row("SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)", [], |r| {
                r.get::<_, bool>(0)
            })
            .map_err(|error| format!("inspect empty cache: {error}"))?
    {
        return Ok(0);
    }
    if id == 0
        && version == CACHE_SCHEMA_VERSION
        && legacy_schema(connection).map_err(|error| format!("inspect legacy cache: {error}"))?
    {
        return Ok(version);
    }
    Err(FOREIGN_CACHE.to_owned())
}

// SQLite can delete or recover a journal before a transaction lets us
// inspect application_id. This cache uses rollback journals, never WAL.
fn check_sidecars(path: &Path) -> Result<(), String> {
    use std::io::{ErrorKind, Read};
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        let sidecar = Path::new(&name);
        // Another writer can finish and unlink its journal between any
        // two filesystem calls. Don't turn that into a hard cache failure.
        match crate::check_write_target(sidecar) {
            Ok(false) => continue,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("inspect cache {suffix}: {error}")),
            Ok(true) => {}
        }
        if suffix != "-journal" {
            return Err(format!(
                "unexpected cache {suffix} file; choose another cache path"
            ));
        }
        let mut journal = match fs::File::open(sidecar) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("inspect cache journal: {error}")),
        };
        // SQLite pager.c writeJournalHdr leaves the magic zero until sync.
        const JOURNAL_MAGIC: [u8; 8] = [0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7];
        let mut magic = [0; 8];
        let length = journal.metadata().map_err(|e| e.to_string())?.len();
        if length != 0
            && (length < 512
                || journal.read_exact(&mut magic).is_err()
                || (magic != [0; 8] && magic != JOURNAL_MAGIC))
        {
            return Err("unrecognized cache journal; choose another cache path".to_owned());
        }
        drop(journal);
        // Don't initialize a new file over an orphaned journal. The first
        // writer of a new cache may still be committing its SQLite header.
        let start = std::time::Instant::now();
        while sidecar.try_exists().map_err(|e| e.to_string())? {
            let mut header = [0; 72];
            if fs::File::open(path)
                .and_then(|mut f| f.read_exact(&mut header))
                .is_ok()
                && header[68..] == (CACHE_APP_ID as u32).to_be_bytes()
            {
                break;
            }
            if !path.is_file() || start.elapsed() >= CACHE_BUSY_TIMEOUT {
                return Err(FOREIGN_CACHE.to_owned());
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    Ok(())
}

impl ProjectCache {
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)
                .map_err(|error| format!("create cache directory: {error}"))?;
        }
        let exists = crate::check_write_target(path)
            .map_err(|error| format!("invalid cache path: {error}"))?;
        let empty = !exists || fs::metadata(path).map_err(|e| e.to_string())?.len() == 0;
        check_sidecars(path)?;
        if !empty {
            // Read ownership before opening for writes (including journal
            // recovery). Recheck under the lock in case another writer won.
            let read = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|error| format!("inspect cache database: {error}"))?;
            read.busy_timeout(CACHE_BUSY_TIMEOUT)
                .map_err(|error| error.to_string())?;
            verified_version(&read, false)?;
        }
        let mut connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        )
        .map_err(|error| format!("open cache database: {error}"))?;
        // Two scans sharing one `--cache-file` (or the default per-project file)
        // otherwise turn a momentary write lock into SQLITE_BUSY, which is a
        // hard cache failure and an exit 2 for a run that did nothing wrong.
        connection
            .busy_timeout(CACHE_BUSY_TIMEOUT)
            .map_err(|error| format!("set cache busy timeout: {error}"))?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("start cache initialization transaction: {error}"))?;
        let mut reset_reason: Option<String> = None;
        let version = verified_version(&transaction, empty)?;
        if transaction
            .pragma_query_value(None, "application_id", |row| row.get::<_, i64>(0))
            .map_err(|error| error.to_string())?
            != CACHE_APP_ID
        {
            transaction
                .pragma_update(None, "application_id", CACHE_APP_ID)
                .map_err(|error| format!("mark cc-uax cache: {error}"))?;
        }
        if version != CACHE_SCHEMA_VERSION {
            transaction
                .execute("DROP TABLE IF EXISTS package_refs", [])
                .map_err(|error| format!("reset cache table: {error}"))?;
            transaction
                .pragma_update(None, "user_version", CACHE_SCHEMA_VERSION)
                .map_err(|error| format!("set cache schema version: {error}"))?;
            // Version 0 is a brand-new database, not a discarded prior cache.
            if version != 0 {
                reset_reason = Some(format!(
                    "cache schema version changed from {version} to {CACHE_SCHEMA_VERSION}; cached analysis was discarded"
                ));
            }
        }
        transaction
            .execute(REFS_SQL, [])
            .map_err(|error| format!("create cache table: {error}"))?;
        transaction
            .execute(META_SQL, [])
            .map_err(|error| format!("create cache meta table: {error}"))?;
        let identity = cache_identity();
        let cached_identity: Option<String> = transaction
            .query_row(
                "SELECT value FROM cache_meta WHERE key = 'tool_version'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| format!("read cache tool version: {error}"))?;
        if cached_identity.as_deref() != Some(identity.as_str()) {
            transaction
                .execute("DELETE FROM package_refs", [])
                .map_err(|error| format!("reset cache for new tool version: {error}"))?;
            transaction
                .execute(
                    "INSERT OR REPLACE INTO cache_meta (key, value) VALUES ('tool_version', ?1)",
                    params![identity],
                )
                .map_err(|error| format!("record cache tool version: {error}"))?;
            if cached_identity.is_some() {
                reset_reason.get_or_insert_with(|| {
                    format!("cache identity changed to {identity}; cached analysis was discarded")
                });
            }
        }

        let mut loaded = HashMap::new();
        {
            let mut statement = transaction
                .prepare(
                    "SELECT file_path, mtime, size, parse, refs, owned_sublevels, editor_only_refs, analysis, reason FROM package_refs",
                )
                .map_err(|error| format!("prepare cache load: {error}"))?;
            let rows = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        CacheEntry {
                            mtime: row.get(1)?,
                            size: row.get(2)?,
                            parse: CachedParse::from_column(row.get::<_, i64>(3)?),
                            references: split_references(&row.get::<_, String>(4)?),
                            owned_sublevels: split_references(&row.get::<_, String>(5)?),
                            editor_only_references: split_references(&row.get::<_, String>(6)?),
                            analysis: None,
                            reason: row.get(8)?,
                        },
                        row.get::<_, Option<String>>(7)?,
                    ))
                })
                .map_err(|error| format!("query cache entries: {error}"))?;
            for row in rows {
                let (path, mut entry, analysis) =
                    row.map_err(|error| format!("decode cache entry: {error}"))?;
                if let Some(analysis) = analysis {
                    entry.analysis = Some(Arc::new(
                        serde_json::from_str(&analysis)
                            .map_err(|error| format!("decode cache analysis: {error}"))?,
                    ));
                }
                loaded.insert(path, entry);
            }
        }
        transaction
            .commit()
            .map_err(|error| format!("commit cache initialization: {error}"))?;
        Ok(Self {
            connection,
            loaded,
            reset_reason,
        })
    }

    /// Reason the on-disk cache was cleared while opening (schema or tool-version
    /// change), if any.
    pub(crate) fn reset_reason(&self) -> Option<&str> {
        self.reset_reason.as_deref()
    }

    pub(crate) fn lookup(&self, key: &str, mtime: i64, size: i64) -> Option<&CacheEntry> {
        self.loaded
            .get(key)
            .filter(|entry| entry.is_fresh(mtime, size))
    }

    pub(crate) fn store(&mut self, current: HashMap<String, CacheEntry>) -> Result<bool, String> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("start cache transaction: {error}"))?;
        let identity: Option<String> = transaction
            .query_row(
                "SELECT value FROM cache_meta WHERE key = 'tool_version'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| format!("check cache identity before storing: {error}"))?;
        let schema: i64 = transaction
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(|error| format!("check cache schema before storing: {error}"))?;
        let application: i64 = transaction
            .pragma_query_value(None, "application_id", |row| row.get(0))
            .map_err(|error| format!("check cache ownership before storing: {error}"))?;
        if application != CACHE_APP_ID
            || identity.as_deref() != Some(cache_identity().as_str())
            || schema != CACHE_SCHEMA_VERSION
        {
            return Err(
                "cache identity changed while scanning; refusing to publish stale analysis"
                    .to_owned(),
            );
        }
        if self.loaded.len() == current.len()
            && current.iter().all(|(path, entry)| {
                self.loaded
                    .get(path)
                    .is_some_and(|loaded| loaded.unchanged(entry))
            })
        {
            return Ok(false);
        }
        {
            let mut delete = transaction
                .prepare("DELETE FROM package_refs WHERE file_path = ?1")
                .map_err(|error| format!("prepare cache delete: {error}"))?;
            for path in self.loaded.keys() {
                if !current.contains_key(path) {
                    delete
                        .execute(params![path])
                        .map_err(|error| format!("delete cache entry: {error}"))?;
                }
            }
            let mut upsert = transaction
                .prepare(
                    "INSERT OR REPLACE INTO package_refs
                     (file_path, mtime, size, parse, refs, owned_sublevels, editor_only_refs, analysis, reason)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                )
                .map_err(|error| format!("prepare cache store: {error}"))?;
            for (path, entry) in &current {
                // Only rewrite rows that are new or actually changed.
                if self
                    .loaded
                    .get(path)
                    .is_some_and(|loaded| loaded.unchanged(entry))
                {
                    continue;
                }
                let analysis = entry
                    .analysis
                    .as_deref()
                    .map(serde_json::to_string)
                    .transpose()
                    .map_err(|error| format!("encode cache analysis: {error}"))?;
                upsert
                    .execute(params![
                        path,
                        entry.mtime,
                        entry.size,
                        entry.parse.to_column(),
                        join_references(&entry.references),
                        join_references(&entry.owned_sublevels),
                        join_references(&entry.editor_only_references),
                        analysis.as_deref(),
                        entry.reason.as_deref(),
                    ])
                    .map_err(|error| format!("store cache entry: {error}"))?;
            }
        }
        transaction
            .commit()
            .map_err(|error| format!("commit cache transaction: {error}"))?;
        self.loaded = current;
        Ok(true)
    }
}

/// Overrides the operating-system cache root for the `System` policy. Meant for
/// CI and tests, which must not write under the user's real profile; the
/// per-project subdirectory and file name are unchanged beneath it.
pub const CACHE_ROOT_ENV: &str = "CC_UAX_CACHE_ROOT";

fn system_cache_root() -> Result<PathBuf, CachePathError> {
    if let Some(root) = env_path(CACHE_ROOT_ENV) {
        return Ok(root);
    }
    if cfg!(target_os = "windows") {
        return env_path("LOCALAPPDATA").ok_or_else(|| unavailable("LOCALAPPDATA"));
    }
    if cfg!(target_os = "macos") {
        return env_path("HOME")
            .map(|home| home.join("Library/Caches"))
            .ok_or_else(|| unavailable("HOME"));
    }
    if let Some(root) = env_path("XDG_CACHE_HOME") {
        return Ok(root);
    }
    env_path("HOME")
        .map(|home| home.join(".cache"))
        .ok_or_else(|| unavailable("XDG_CACHE_HOME or HOME"))
}

fn env_path(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn unavailable(variable: &str) -> CachePathError {
    CachePathError {
        message: format!("system cache directory unavailable: {variable} is not set"),
    }
}

fn project_cache_key(project_root: &Path) -> String {
    let normalized = project_root.to_string_lossy().replace('\\', "/");
    let normalized = if cfg!(target_os = "windows") {
        normalized.to_ascii_lowercase()
    } else {
        normalized
    };
    let mut hash = 0xcbf29ce484222325u64;
    for byte in normalized.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let name = project_root
        .file_name()
        .and_then(|value| value.to_str())
        .map(sanitize_component)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "project".to_string());
    format!("{name}-{hash:016x}")
}

fn sanitize_component(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_string()
}

fn join_references(references: &[String]) -> String {
    references.join("\n")
}

fn split_references(value: &str) -> Vec<String> {
    if value.is_empty() {
        Vec::new()
    } else {
        value.split('\n').map(str::to_owned).collect()
    }
}
