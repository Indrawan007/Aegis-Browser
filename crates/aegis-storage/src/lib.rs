#![forbid(unsafe_code)]
//! Partitioned persistent storage for Aegis (M5 foundation).
//!
//! This crate owns SQLite-backed storage for cookies, localStorage, permissions,
//! and privacy events. It enforces partition boundaries using
//! [`aegis_core::StoragePartitionKey`] and never exposes raw filesystem access to
//! renderer/network code.
//!
//! Design notes:
//! - One SQLite database per browser profile (caller chooses path).
//! - Schema is versioned (`PRAGMA user_version`) and migrated forward.
//! - Corrupt databases are quarantined and recreated (fail-safe, no crash).
//! - Opaque origins are rejected for persistent storage.
//! - Cookies are partitioned by `(top_level_site, origin)` like other storage.
//! - No secrets are logged.

mod cookie;
mod error;

pub use cookie::{CookieInput, CookieRequestContext, SameSite, StoredCookie};
pub use error::StorageError;

use std::fs;
use std::path::{Path, PathBuf};

use aegis_core::{Origin, Site, StoragePartitionKey, UnixMillis};
use rusqlite::{Connection, OptionalExtension, params};

/// Configuration for a storage profile database.
#[derive(Clone, Debug)]
pub struct StorageConfig {
    pub db_path: PathBuf,
}

impl StorageConfig {
    #[must_use]
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        Self {
            db_path: db_path.into(),
        }
    }
}

/// SQLite-backed storage service.
#[derive(Debug)]
pub struct StorageService {
    conn: Connection,
    db_path: PathBuf,
}

impl StorageService {
    /// Open (or create) a profile storage database.
    pub fn open(config: StorageConfig) -> Result<Self, StorageError> {
        if let Some(parent) = config.db_path.parent() {
            fs::create_dir_all(parent)?;
        }
        if config.db_path.exists() && !config.db_path.is_file() {
            return Err(StorageError::NotAFile(config.db_path.display().to_string()));
        }

        let mut conn = match open_connection(&config.db_path) {
            Ok(conn) => conn,
            Err(err) if is_corruption(&err) => {
                quarantine_db(&config.db_path)?;
                open_connection(&config.db_path)?
            }
            Err(err) => return Err(err),
        };
        if let Err(err) = initialize(&conn) {
            // Quarantine corrupt/unreadable DB and retry once with a fresh file.
            if is_corruption(&err) {
                drop(conn);
                quarantine_db(&config.db_path)?;
                conn = open_connection(&config.db_path)?;
                initialize(&conn)?;
            } else {
                return Err(err);
            }
        }

        Ok(Self {
            conn,
            db_path: config.db_path,
        })
    }

    #[must_use]
    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// Store or replace a localStorage value for a partition.
    pub fn local_storage_set(
        &self,
        partition: &StoragePartitionKey,
        key: &str,
        value: &[u8],
    ) -> Result<(), StorageError> {
        let partition_id = self.ensure_partition(partition)?;
        self.conn.execute(
            "INSERT INTO local_storage(partition_id, key, value) VALUES (?1, ?2, ?3)
             ON CONFLICT(partition_id, key) DO UPDATE SET value = excluded.value",
            params![partition_id, key, value],
        )?;
        Ok(())
    }

    /// Read a localStorage value for a partition.
    pub fn local_storage_get(
        &self,
        partition: &StoragePartitionKey,
        key: &str,
    ) -> Result<Option<Vec<u8>>, StorageError> {
        let Some(partition_id) = self.partition_id(partition)? else {
            return Ok(None);
        };
        self.conn
            .query_row(
                "SELECT value FROM local_storage WHERE partition_id = ?1 AND key = ?2",
                params![partition_id, key],
                |row| row.get(0),
            )
            .optional()
            .map_err(StorageError::from)
    }

    /// Remove a localStorage key.
    pub fn local_storage_remove(
        &self,
        partition: &StoragePartitionKey,
        key: &str,
    ) -> Result<bool, StorageError> {
        let Some(partition_id) = self.partition_id(partition)? else {
            return Ok(false);
        };
        let changed = self.conn.execute(
            "DELETE FROM local_storage WHERE partition_id = ?1 AND key = ?2",
            params![partition_id, key],
        )?;
        Ok(changed > 0)
    }

    /// List localStorage keys for a partition.
    pub fn local_storage_keys(
        &self,
        partition: &StoragePartitionKey,
    ) -> Result<Vec<String>, StorageError> {
        let Some(partition_id) = self.partition_id(partition)? else {
            return Ok(Vec::new());
        };
        let mut stmt = self
            .conn
            .prepare("SELECT key FROM local_storage WHERE partition_id = ?1 ORDER BY key ASC")?;
        let rows = stmt.query_map(params![partition_id], |row| row.get(0))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StorageError::from)
    }

    /// Clear all localStorage for a partition.
    pub fn local_storage_clear(&self, partition: &StoragePartitionKey) -> Result<(), StorageError> {
        let Some(partition_id) = self.partition_id(partition)? else {
            return Ok(());
        };
        self.conn.execute(
            "DELETE FROM local_storage WHERE partition_id = ?1",
            params![partition_id],
        )?;
        Ok(())
    }

    /// Set a cookie in a partition. Existing cookie with same name/domain/path is replaced.
    pub fn set_cookie(
        &self,
        partition: &StoragePartitionKey,
        request_url: &url::Url,
        input: &CookieInput,
        now: UnixMillis,
    ) -> Result<(), StorageError> {
        self.set_cookie_from_header(partition, request_url, input, now)
    }

    /// Store a parsed cookie (alias used by network/browser integration).
    pub fn set_cookie_from_header(
        &self,
        partition: &StoragePartitionKey,
        request_url: &url::Url,
        input: &CookieInput,
        now: UnixMillis,
    ) -> Result<(), StorageError> {
        input.validate()?;
        let partition_id = self.ensure_partition(partition)?;
        let domain = cookie::normalize_domain(request_url, input.domain.as_deref())?;
        let path = input
            .path
            .clone()
            .unwrap_or_else(|| cookie::default_path(request_url));

        // Expired cookie set => delete.
        if input.expires_at.is_some_and(|exp| exp.is_expired_at(now)) {
            self.conn.execute(
                "DELETE FROM cookies WHERE partition_id=?1 AND domain=?2 AND path=?3 AND name=?4",
                params![partition_id, domain, path, input.name],
            )?;
            return Ok(());
        }

        self.conn.execute(
            "INSERT INTO cookies(partition_id, name, value, domain, path, expires_at, secure, http_only, same_site)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(partition_id, domain, path, name) DO UPDATE SET
                value=excluded.value,
                expires_at=excluded.expires_at,
                secure=excluded.secure,
                http_only=excluded.http_only,
                same_site=excluded.same_site",
            params![
                partition_id,
                input.name,
                input.value.as_bytes(),
                domain,
                path,
                input.expires_at.map(|v| v.0 as i64),
                bool_to_i64(input.secure),
                bool_to_i64(input.http_only),
                input.same_site.as_str(),
            ],
        )?;
        Ok(())
    }

    /// Return cookies matching a request URL for this partition.
    ///
    /// `include_http_only` should be false for JS `document.cookie` contexts.
    pub fn cookies_for_url(
        &self,
        partition: &StoragePartitionKey,
        request_url: &url::Url,
        include_http_only: bool,
        now: UnixMillis,
    ) -> Result<Vec<StoredCookie>, StorageError> {
        self.cookies_for_url_with_context(
            partition,
            request_url,
            include_http_only,
            now,
            CookieRequestContext::same_site(),
        )
    }

    /// Same as [`Self::cookies_for_url`] but evaluates SameSite against request context.
    pub fn cookies_for_url_with_context(
        &self,
        partition: &StoragePartitionKey,
        request_url: &url::Url,
        include_http_only: bool,
        now: UnixMillis,
        context: CookieRequestContext,
    ) -> Result<Vec<StoredCookie>, StorageError> {
        let Some(partition_id) = self.partition_id(partition)? else {
            return Ok(Vec::new());
        };
        let host = request_url
            .host_str()
            .ok_or_else(|| StorageError::InvalidCookie("URL has no host".into()))?
            .to_ascii_lowercase();
        let request_path = request_url.path().to_owned();
        let is_https = request_url.scheme() == "https";

        let mut stmt = self.conn.prepare(
            "SELECT name, value, domain, path, expires_at, secure, http_only, same_site
             FROM cookies WHERE partition_id = ?1",
        )?;
        let mut out = Vec::new();
        let rows = stmt.query_map(params![partition_id], |row| {
            let expires: Option<i64> = row.get(4)?;
            Ok(StoredCookieRow {
                name: row.get(0)?,
                value: row.get::<_, Vec<u8>>(1)?,
                domain: row.get(2)?,
                path: row.get(3)?,
                expires_at: expires.map(|v| UnixMillis(v as u64)),
                secure: row.get::<_, i64>(5)? != 0,
                http_only: row.get::<_, i64>(6)? != 0,
                same_site: row.get::<_, String>(7)?,
            })
        })?;
        for row in rows {
            let row = row?;
            if row.expires_at.is_some_and(|exp| exp.is_expired_at(now)) {
                continue;
            }
            if !include_http_only && row.http_only {
                continue;
            }
            if row.secure && !is_https {
                continue;
            }
            if !cookie::domain_matches(&host, &row.domain) {
                continue;
            }
            if !cookie::path_matches(&request_path, &row.path) {
                continue;
            }
            let same_site = SameSite::parse(&row.same_site)?;
            // Navigations belong to the site where they lead, also those that
            // another site started.
            let is_foreign_form = context.is_top_level_navigation && !context.is_safe_method;
            let is_cross_site = !partition.is_first_party() || is_foreign_form;
            if !cookie::same_site_allows(same_site, is_cross_site, context) {
                continue;
            }
            out.push(StoredCookie {
                name: row.name,
                value: String::from_utf8_lossy(&row.value).into_owned(),
                domain: row.domain,
                path: row.path,
                expires_at: row.expires_at,
                secure: row.secure,
                http_only: row.http_only,
                same_site,
            });
        }
        Ok(out)
    }

    /// Delete a specific cookie.
    pub fn delete_cookie(
        &self,
        partition: &StoragePartitionKey,
        domain: &str,
        path: &str,
        name: &str,
    ) -> Result<bool, StorageError> {
        let Some(partition_id) = self.partition_id(partition)? else {
            return Ok(false);
        };
        let changed = self.conn.execute(
            "DELETE FROM cookies WHERE partition_id=?1 AND domain=?2 AND path=?3 AND name=?4",
            params![partition_id, domain, path, name],
        )?;
        Ok(changed > 0)
    }

    /// Build a `Cookie` request header value for matching cookies.
    ///
    /// Returns `None` when no cookie applies.
    pub fn cookie_header_for_url(
        &self,
        partition: &StoragePartitionKey,
        request_url: &url::Url,
        include_http_only: bool,
        now: UnixMillis,
        context: CookieRequestContext,
    ) -> Result<Option<String>, StorageError> {
        let cookies = self.cookies_for_url_with_context(
            partition,
            request_url,
            include_http_only,
            now,
            context,
        )?;
        if cookies.is_empty() {
            return Ok(None);
        }
        let value = cookies
            .into_iter()
            .map(|c| format!("{}={}", c.name, c.value))
            .collect::<Vec<_>>()
            .join("; ");
        Ok(Some(value))
    }

    /// Parse and store `Set-Cookie` response header values for a request URL.
    ///
    /// Invalid individual headers are reported but do not prevent other headers
    /// from being applied.
    pub fn apply_set_cookie_headers(
        &self,
        partition: &StoragePartitionKey,
        request_url: &url::Url,
        headers: &[String],
        now: UnixMillis,
    ) -> Result<usize, StorageError> {
        let mut stored = 0usize;
        let mut first_error: Option<StorageError> = None;
        for header in headers {
            match CookieInput::parse_set_cookie(header, now) {
                Ok(input) => {
                    self.set_cookie(partition, request_url, &input, now)?;
                    stored += 1;
                }
                Err(err) => {
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                }
            }
        }
        if stored == 0 {
            if let Some(err) = first_error {
                return Err(err);
            }
        }
        Ok(stored)
    }

    /// Apply `Set-Cookie` headers from an HTTP response header list.
    pub fn apply_response_headers(
        &self,
        partition: &StoragePartitionKey,
        request_url: &url::Url,
        headers: &[(String, String)],
        now: UnixMillis,
    ) -> Result<usize, StorageError> {
        let values: Vec<String> = headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
            .map(|(_, value)| value.clone())
            .collect();
        self.apply_set_cookie_headers(partition, request_url, &values, now)
    }

    /// Remove expired cookies across all partitions.
    pub fn clear_expired_cookies(&self, now: UnixMillis) -> Result<usize, StorageError> {
        let changed = self.conn.execute(
            "DELETE FROM cookies WHERE expires_at IS NOT NULL AND expires_at <= ?1",
            params![now.0 as i64],
        )?;
        Ok(changed)
    }

    /// Record a permission decision for a top-level site + origin.
    pub fn set_permission(
        &self,
        top_level_site: &Site,
        origin: &Origin,
        permission: &str,
        state: &str,
        expires_at: Option<UnixMillis>,
    ) -> Result<(), StorageError> {
        self.conn.execute(
            "INSERT INTO permissions(top_level_site, origin, permission, state, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(top_level_site, origin, permission) DO UPDATE SET
                state=excluded.state,
                expires_at=excluded.expires_at",
            params![
                top_level_site.as_str(),
                origin.ascii_serialization(),
                permission,
                state,
                expires_at.map(|v| v.0 as i64),
            ],
        )?;
        Ok(())
    }

    /// Read a permission decision. Expired permissions are treated as absent.
    pub fn get_permission(
        &self,
        top_level_site: &Site,
        origin: &Origin,
        permission: &str,
        now: UnixMillis,
    ) -> Result<Option<(String, Option<UnixMillis>)>, StorageError> {
        let row = self
            .conn
            .query_row(
                "SELECT state, expires_at FROM permissions
                 WHERE top_level_site=?1 AND origin=?2 AND permission=?3",
                params![
                    top_level_site.as_str(),
                    origin.ascii_serialization(),
                    permission
                ],
                |row| {
                    let state: String = row.get(0)?;
                    let expires: Option<i64> = row.get(1)?;
                    Ok((state, expires.map(|v| UnixMillis(v as u64))))
                },
            )
            .optional()?;
        Ok(match row {
            Some((_, Some(expires))) if expires.is_expired_at(now) => None,
            other => other,
        })
    }

    /// Append a privacy event (local-only metadata).
    pub fn record_privacy_event(
        &self,
        occurred_at: UnixMillis,
        kind: &str,
        top_level_site: Option<&Site>,
        origin: Option<&Origin>,
        detail: &str,
    ) -> Result<(), StorageError> {
        self.conn.execute(
            "INSERT INTO privacy_events(occurred_at, kind, top_level_site, origin, detail)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                occurred_at.0 as i64,
                kind,
                top_level_site.map(Site::as_str),
                origin.map(Origin::ascii_serialization),
                detail,
            ],
        )?;
        Ok(())
    }

    pub fn privacy_event_count(&self) -> Result<u64, StorageError> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM privacy_events", [], |row| row.get(0))?;
        Ok(count as u64)
    }

    /// Delete a single partition's storage (cookies/localStorage).
    pub fn delete_partition(&self, partition: &StoragePartitionKey) -> Result<(), StorageError> {
        let Some(partition_id) = self.partition_id(partition)? else {
            return Ok(());
        };
        self.conn.execute(
            "DELETE FROM partitions WHERE partition_id = ?1",
            params![partition_id],
        )?;
        Ok(())
    }

    /// Delete all storage for a top-level site (all origins/partitions under it).
    pub fn delete_site_data(&self, top_level_site: &Site) -> Result<(), StorageError> {
        self.conn.execute("BEGIN IMMEDIATE", [])?;
        let result = (|| {
            self.conn.execute(
                "DELETE FROM partitions WHERE top_level_site = ?1",
                params![top_level_site.as_str()],
            )?;
            self.conn.execute(
                "DELETE FROM permissions WHERE top_level_site = ?1",
                params![top_level_site.as_str()],
            )?;
            self.conn.execute(
                "DELETE FROM privacy_events WHERE top_level_site = ?1",
                params![top_level_site.as_str()],
            )?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.conn.execute("COMMIT", [])?;
                Ok(())
            }
            Err(err) => {
                let _ = self.conn.execute("ROLLBACK", []);
                Err(err)
            }
        }
    }

    /// Clear all profile data (all partitions, permissions, privacy events).
    pub fn clear_all(&self) -> Result<(), StorageError> {
        self.conn.execute_batch(
            "BEGIN IMMEDIATE;
             DELETE FROM partitions;
             DELETE FROM permissions;
             DELETE FROM privacy_events;
             DELETE FROM meta;
             COMMIT;",
        )?;
        Ok(())
    }

    /// Count partitions for a site (test/diagnostic helper).
    pub fn partition_count_for_site(&self, top_level_site: &Site) -> Result<u64, StorageError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM partitions WHERE top_level_site = ?1",
            params![top_level_site.as_str()],
            |row| row.get(0),
        )?;
        Ok(count as u64)
    }

    fn ensure_partition(&self, partition: &StoragePartitionKey) -> Result<i64, StorageError> {
        if partition.origin.is_opaque() {
            return Err(StorageError::OpaquePartition);
        }
        let now = UnixMillis::now().0 as i64;
        self.conn.execute(
            "INSERT INTO partitions(top_level_site, origin, created_at, key_id)
             VALUES (?1, ?2, ?3, NULL)
             ON CONFLICT(top_level_site, origin) DO NOTHING",
            params![
                partition.top_level_site.as_str(),
                partition.origin.ascii_serialization(),
                now
            ],
        )?;
        self.partition_id(partition)?
            .ok_or_else(|| rusqlite::Error::QueryReturnedNoRows.into())
    }

    fn partition_id(&self, partition: &StoragePartitionKey) -> Result<Option<i64>, StorageError> {
        if partition.origin.is_opaque() {
            return Err(StorageError::OpaquePartition);
        }
        self.conn
            .query_row(
                "SELECT partition_id FROM partitions WHERE top_level_site = ?1 AND origin = ?2",
                params![
                    partition.top_level_site.as_str(),
                    partition.origin.ascii_serialization()
                ],
                |row| row.get(0),
            )
            .optional()
            .map_err(StorageError::from)
    }
}

#[derive(Debug)]
struct StoredCookieRow {
    name: String,
    value: Vec<u8>,
    domain: String,
    path: String,
    expires_at: Option<UnixMillis>,
    secure: bool,
    http_only: bool,
    same_site: String,
}

fn bool_to_i64(value: bool) -> i64 {
    if value { 1 } else { 0 }
}

fn open_connection(path: &Path) -> Result<Connection, StorageError> {
    let conn = Connection::open(path)?;
    // Use DELETE mode first for initialization/recovery safety; callers still get WAL below.
    conn.execute_batch(
        "PRAGMA foreign_keys=ON;
         PRAGMA busy_timeout=5000;",
    )?;
    Ok(conn)
}

fn initialize(conn: &Connection) -> Result<(), StorageError> {
    conn.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;",
    )?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version > 1 {
        return Err(StorageError::Database(
            rusqlite::Error::InvalidParameterName("unsupported storage schema version".into()),
        ));
    }
    if version == 0 {
        conn.execute_batch(
            "BEGIN IMMEDIATE;
             CREATE TABLE IF NOT EXISTS meta (
               key TEXT PRIMARY KEY,
               value BLOB NOT NULL
             );
             CREATE TABLE IF NOT EXISTS partitions (
               partition_id INTEGER PRIMARY KEY,
               top_level_site TEXT NOT NULL,
               origin TEXT NOT NULL,
               created_at INTEGER NOT NULL,
               key_id INTEGER,
               UNIQUE(top_level_site, origin)
             );
             CREATE TABLE IF NOT EXISTS cookies (
               partition_id INTEGER NOT NULL REFERENCES partitions(partition_id) ON DELETE CASCADE,
               name TEXT NOT NULL,
               value BLOB NOT NULL,
               domain TEXT NOT NULL,
               path TEXT NOT NULL,
               expires_at INTEGER,
               secure INTEGER NOT NULL,
               http_only INTEGER NOT NULL,
               same_site INTEGER NOT NULL,
               PRIMARY KEY(partition_id, domain, path, name)
             );
             CREATE TABLE IF NOT EXISTS local_storage (
               partition_id INTEGER NOT NULL REFERENCES partitions(partition_id) ON DELETE CASCADE,
               key TEXT NOT NULL,
               value BLOB NOT NULL,
               PRIMARY KEY(partition_id, key)
             );
             CREATE TABLE IF NOT EXISTS permissions (
               top_level_site TEXT NOT NULL,
               origin TEXT NOT NULL,
               permission TEXT NOT NULL,
               state TEXT NOT NULL,
               expires_at INTEGER,
               PRIMARY KEY(top_level_site, origin, permission)
             );
             CREATE TABLE IF NOT EXISTS privacy_events (
               id INTEGER PRIMARY KEY,
               occurred_at INTEGER NOT NULL,
               kind TEXT NOT NULL,
               top_level_site TEXT,
               origin TEXT,
               detail TEXT
             );
             PRAGMA user_version = 1;
             COMMIT;",
        )?;
    }
    Ok(())
}

fn is_corruption(err: &StorageError) -> bool {
    match err {
        StorageError::Database(db) => matches!(
            db,
            rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error {
                    code: rusqlite::ffi::ErrorCode::DatabaseCorrupt
                        | rusqlite::ffi::ErrorCode::NotADatabase,
                    ..
                },
                _
            )
        ),
        _ => false,
    }
}

fn quarantine_db(path: &Path) -> Result<(), StorageError> {
    if !path.exists() {
        return Ok(());
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let mut backup = path.as_os_str().to_os_string();
    backup.push(format!(".corrupt-{ts}"));
    let backup_path = PathBuf::from(backup);
    fs::rename(path, &backup_path)?;
    // best-effort cleanup of WAL/SHM sidecar files
    for suffix in ["-wal", "-shm"] {
        let mut p = path.as_os_str().to_os_string();
        p.push(suffix);
        let _ = fs::remove_file(PathBuf::from(p));
    }
    Ok(())
}
