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
//! - Cookies are partitioned by the top-level site and the site of the origin, as
//!   the origins of a site can share them.
//! - Cookies without an end and privacy events last as long as the browser runs.
//! - No secrets are logged.

mod cookie;
mod date;
mod error;
mod history;
mod settings;

pub use cookie::{CookieInput, CookieRequestContext, SameSite, StoredCookie};
pub use error::StorageError;
pub use history::HistoryEntry;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use aegis_core::{Origin, Site, StoragePartitionKey, UnixMillis};
use rusqlite::{Connection, OptionalExtension, params};

/// Cookies that one partition can have. Those that came first go first.
const MAX_COOKIES: usize = 180;
/// Bytes that all origins of one site can store together.
const MAX_SITE_BYTES: u64 = 32 * 1024 * 1024;
/// Names of the files in the directory of a profile.
const DATABASE_NAME: &str = "profile.sqlite3";
const LOCK_NAME: &str = "lock";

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

/// What a site stores.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteUsage {
    pub site: Site,
    pub cookies: u64,
    /// Bytes in the local storage.
    pub bytes: u64,
    /// Pages of the site in the history.
    pub visits: u64,
    /// Settings that the user changed for the site.
    pub choices: u64,
}

/// SQLite-backed storage service.
#[derive(Debug)]
pub struct StorageService {
    conn: Connection,
    db_path: PathBuf,
    local: RefCell<LocalState>,
    /// Whether the last database could not be read, so that this one is new.
    was_damaged: bool,
    /// Locked as long as this service uses the profile.
    _lock: Option<File>,
}

/// What is known about local storage without asking the database.
#[derive(Debug, Default)]
struct LocalState {
    /// Changes of each partition so far, counted from `floor`.
    versions: HashMap<StoragePartitionKey, u64>,
    /// Higher than all versions before data was deleted.
    floor: u64,
    /// Bytes that sites store.
    bytes: HashMap<Site, u64>,
}

impl LocalState {
    fn version(&self, partition: &StoragePartitionKey) -> u64 {
        self.versions.get(partition).copied().unwrap_or(self.floor)
    }

    fn note_change(&mut self, partition: &StoragePartitionKey) {
        let version = self.version(partition) + 1;
        self.versions.insert(partition.clone(), version);
    }

    /// Something was deleted without a look at the partitions.
    fn forget(&mut self) {
        let highest = self.versions.values().copied().max().unwrap_or(0);
        self.floor = self.floor.max(highest) + (1 << 32);
        self.versions.clear();
        self.bytes.clear();
    }
}

impl StorageService {
    /// Open the profile in a directory that only the user can read, or create it.
    /// No other browser can use it at the same time.
    pub fn open_profile(directory: &Path) -> Result<Self, StorageError> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
        let mut options = OpenOptions::new();
        options.create(true).append(true).mode(0o600);
        let lock = options.open(directory.join(LOCK_NAME))?;
        lock.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => StorageError::ProfileInUse,
            TryLockError::Error(error) => error.into(),
        })?;
        let database = directory.join(DATABASE_NAME);
        // SQLite gives the files that it adds the same permissions.
        options.open(&database)?;
        let mut storage = Self::open(StorageConfig::new(database))?;
        storage._lock = Some(lock);
        // The last browser could have crashed.
        storage.end_session()?;
        Ok(storage)
    }

    /// Delete what does not outlive the browser: cookies without an end, and
    /// privacy events, which tell what the user visited.
    pub fn end_session(&self) -> Result<(), StorageError> {
        let now = UnixMillis::now();
        self.clear_expired_cookies(now)?;
        self.delete_old_visits(now)?;
        self.conn.execute_batch(
            "BEGIN IMMEDIATE;
             DELETE FROM cookies WHERE expires_at IS NULL;
             DELETE FROM privacy_events;
             DELETE FROM partitions WHERE
               partition_id NOT IN (SELECT partition_id FROM cookies)
               AND partition_id NOT IN (SELECT partition_id FROM local_storage);
             COMMIT;",
        )?;
        self.shrink_log();
        Ok(())
    }

    /// Deleted data can still be in the log of the database until this. It stays
    /// there if somebody reads it now, which does no harm.
    fn shrink_log(&self) {
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }

    /// Open (or create) a profile storage database.
    pub fn open(config: StorageConfig) -> Result<Self, StorageError> {
        if let Some(parent) = config.db_path.parent() {
            fs::create_dir_all(parent)?;
        }
        if config.db_path.exists() && !config.db_path.is_file() {
            return Err(StorageError::NotAFile(config.db_path.display().to_string()));
        }

        let mut was_damaged = false;
        let mut conn = match open_connection(&config.db_path) {
            Ok(conn) => conn,
            Err(err) if is_corruption(&err) => {
                was_damaged = true;
                quarantine_db(&config.db_path)?;
                open_connection(&config.db_path)?
            }
            Err(err) => return Err(err),
        };
        if let Err(err) = initialize(&conn) {
            // Quarantine corrupt/unreadable DB and retry once with a fresh file.
            if is_corruption(&err) {
                was_damaged = true;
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
            local: RefCell::default(),
            was_damaged,
            _lock: None,
        })
    }

    /// Whether the database could not be read. A copy of it is next to the new one,
    /// until the user deletes everything.
    #[must_use]
    pub fn was_damaged(&self) -> bool {
        self.was_damaged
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
        let old = self.local_storage_get(partition, key)?;
        let old = old.map_or(0, |old| key.len() + old.len()) as u64;
        let used = self.local_bytes(&partition.top_level_site)?;
        let used = used.saturating_sub(old) + (key.len() + value.len()) as u64;
        if used > MAX_SITE_BYTES {
            return Err(StorageError::Full);
        }
        let partition_id = self.ensure_partition(partition)?;
        self.conn.execute(
            "INSERT INTO local_storage(partition_id, key, value) VALUES (?1, ?2, ?3)
             ON CONFLICT(partition_id, key) DO UPDATE SET value = excluded.value",
            params![partition_id, key, value],
        )?;
        let mut local = self.local.borrow_mut();
        local.bytes.insert(partition.top_level_site.clone(), used);
        local.note_change(partition);
        Ok(())
    }

    /// Bytes that a site has in its local storage.
    fn local_bytes(&self, site: &Site) -> Result<u64, StorageError> {
        if let Some(&bytes) = self.local.borrow().bytes.get(site) {
            return Ok(bytes);
        }
        let bytes: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(LENGTH(CAST(key AS BLOB)) + LENGTH(value)), 0)
             FROM local_storage JOIN partitions USING (partition_id)
             WHERE top_level_site = ?1",
            params![site.as_str()],
            |row| row.get(0),
        )?;
        let bytes = bytes as u64;
        self.local.borrow_mut().bytes.insert(site.clone(), bytes);
        Ok(bytes)
    }

    /// A number that changes with the local storage of a partition: by one for each
    /// call that changes something.
    #[must_use]
    pub fn local_storage_version(&self, partition: &StoragePartitionKey) -> u64 {
        self.local.borrow().version(partition)
    }

    /// All localStorage keys and values of a partition.
    pub fn local_storage_items(
        &self,
        partition: &StoragePartitionKey,
    ) -> Result<Vec<(String, Vec<u8>)>, StorageError> {
        let Some(partition_id) = self.partition_id(partition)? else {
            return Ok(Vec::new());
        };
        let mut stmt = self.conn.prepare_cached(
            "SELECT key, value FROM local_storage WHERE partition_id = ?1 ORDER BY key ASC",
        )?;
        let rows = stmt.query_map(params![partition_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StorageError::from)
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
        if changed > 0 {
            let mut local = self.local.borrow_mut();
            local.bytes.remove(&partition.top_level_site);
            local.note_change(partition);
        }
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
        let mut local = self.local.borrow_mut();
        local.bytes.remove(&partition.top_level_site);
        local.note_change(partition);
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
        if input.secure && !cookie::is_trustworthy(request_url) {
            return Err(StorageError::InvalidCookie(
                "Secure needs a secure connection".into(),
            ));
        }
        let partition_id = self.ensure_partition(&cookie_partition(partition)?)?;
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
        // The number of a row stays the same when its cookie changes.
        self.conn.execute(
            "DELETE FROM cookies WHERE partition_id = ?1 AND rowid IN (
               SELECT rowid FROM cookies WHERE partition_id = ?1
               ORDER BY rowid DESC LIMIT -1 OFFSET ?2)",
            params![partition_id, MAX_COOKIES as i64],
        )?;
        Ok(())
    }

    /// Store a cookie that a script wrote. Scripts cannot touch those that only
    /// servers may read.
    pub fn set_script_cookie(
        &self,
        partition: &StoragePartitionKey,
        page_url: &url::Url,
        text: &str,
        now: UnixMillis,
    ) -> Result<(), StorageError> {
        let mut input = CookieInput::parse_set_cookie(text, now)?;
        let domain = cookie::normalize_domain(page_url, input.domain.as_deref())?;
        let path = input.path.clone();
        let path = path.unwrap_or_else(|| cookie::default_path(page_url));
        let is_hidden = match self.partition_id(&cookie_partition(partition)?)? {
            Some(partition_id) => self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM cookies WHERE partition_id = ?1 AND domain = ?2
                   AND path = ?3 AND name = ?4 AND http_only = 1)",
                params![partition_id, domain, path, input.name],
                |row| row.get(0),
            )?,
            None => false,
        };
        if input.http_only || is_hidden {
            return Err(StorageError::InvalidCookie(
                "the cookie belongs to the server".into(),
            ));
        }
        let latest = now.saturating_add_secs(cookie::MAX_SCRIPT_AGE);
        input.expires_at = input.expires_at.map(|time| time.min(latest));
        self.set_cookie(partition, page_url, &input, now)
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
        let Some(partition_id) = self.partition_id(&cookie_partition(partition)?)? else {
            return Ok(Vec::new());
        };
        let host = request_url
            .host_str()
            .ok_or_else(|| StorageError::InvalidCookie("URL has no host".into()))?
            .to_ascii_lowercase();
        let request_path = request_url.path().to_owned();
        let is_trustworthy = cookie::is_trustworthy(request_url);

        let mut stmt = self.conn.prepare_cached(
            "SELECT name, value, domain, path, expires_at, secure, http_only, same_site
             FROM cookies WHERE partition_id = ?1 ORDER BY LENGTH(path) DESC, rowid",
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
            if row.secure && !is_trustworthy {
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
            let is_cross_site = !partition.is_first_party() || context.is_from_other_site;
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
        let Some(partition_id) = self.partition_id(&cookie_partition(partition)?)? else {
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
            let result = CookieInput::parse_set_cookie(header, now)
                .and_then(|input| self.set_cookie(partition, request_url, &input, now));
            match result {
                Ok(()) => stored += 1,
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

    /// The sites that the browser knows something about, in the order of the alphabet.
    pub fn sites(&self) -> Result<Vec<SiteUsage>, StorageError> {
        self.usage(None)
    }

    /// What one site stores.
    pub fn site_usage(&self, site: &Site) -> Result<SiteUsage, StorageError> {
        let usage = self.usage(Some(site))?.pop();
        Ok(usage.unwrap_or_else(|| SiteUsage {
            site: site.clone(),
            cookies: 0,
            bytes: 0,
            visits: 0,
            choices: 0,
        }))
    }

    fn usage(&self, site: Option<&Site>) -> Result<Vec<SiteUsage>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT top_level_site,
               (SELECT COUNT(*) FROM cookies WHERE partition_id = partitions.partition_id),
               (SELECT COALESCE(SUM(LENGTH(CAST(key AS BLOB)) + LENGTH(value)), 0)
                FROM local_storage WHERE partition_id = partitions.partition_id),
               0, 0 FROM partitions WHERE ?1 IS NULL OR top_level_site = ?1
             UNION ALL
             SELECT top_level_site, 0, 0, COUNT(*), 0 FROM history
             WHERE ?1 IS NULL OR top_level_site = ?1 GROUP BY top_level_site
             UNION ALL
             SELECT top_level_site, 0, 0, 0, COUNT(*) FROM permissions
             WHERE ?1 IS NULL OR top_level_site = ?1 GROUP BY top_level_site",
        )?;
        let rows = stmt.query_map(params![site.map(Site::as_str)], |row| {
            let number = |index: usize| row.get::<_, i64>(index).map(|number| number as u64);
            Ok((
                row.get::<_, String>(0)?,
                [number(1)?, number(2)?, number(3)?, number(4)?],
            ))
        })?;
        let mut sites = BTreeMap::new();
        for row in rows {
            let (site, numbers) = row?;
            let sums: &mut [u64; 4] = sites.entry(site).or_default();
            for (sum, number) in sums.iter_mut().zip(numbers) {
                *sum += number;
            }
        }
        let usage = |(site, [cookies, bytes, visits, choices]): (String, [u64; 4])| {
            let site = Site::parse(&site).ok()?;
            (cookies + bytes + visits + choices > 0).then_some(SiteUsage {
                site,
                cookies,
                bytes,
                visits,
                choices,
            })
        };
        Ok(sites.into_iter().filter_map(usage).collect())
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
        self.local.borrow_mut().forget();
        Ok(())
    }

    /// Delete the cookies and the local storage of a site, but nothing else about it.
    pub fn delete_stored_data(&self, top_level_site: &Site) -> Result<(), StorageError> {
        self.conn.execute(
            "DELETE FROM partitions WHERE top_level_site = ?1",
            params![top_level_site.as_str()],
        )?;
        self.local.borrow_mut().forget();
        self.shrink_log();
        Ok(())
    }

    /// Delete everything about a top-level site: what all of its origins store, its
    /// visits, and what the user chose for it.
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
            self.conn.execute(
                "DELETE FROM history WHERE top_level_site = ?1",
                params![top_level_site.as_str()],
            )?;
            Ok(())
        })();
        self.local.borrow_mut().forget();
        match result {
            Ok(()) => {
                self.conn.execute("COMMIT", [])?;
                self.shrink_log();
                Ok(())
            }
            Err(err) => {
                let _ = self.conn.execute("ROLLBACK", []);
                Err(err)
            }
        }
    }

    /// Clear all profile data: all partitions, permissions, history, and privacy events.
    pub fn clear_all(&self) -> Result<(), StorageError> {
        self.conn.execute_batch(
            "BEGIN IMMEDIATE;
             DELETE FROM partitions;
             DELETE FROM permissions;
             DELETE FROM history;
             DELETE FROM privacy_events;
             DELETE FROM meta;
             COMMIT;",
        )?;
        self.local.borrow_mut().forget();
        self.shrink_log();
        self.delete_damaged_copies()
    }

    /// Delete databases that could not be read. They hold the data of the user too.
    fn delete_damaged_copies(&self) -> Result<(), StorageError> {
        let Some(name) = self.db_path.file_name().and_then(|name| name.to_str()) else {
            return Ok(());
        };
        let start = format!("{name}{DAMAGED_MARK}");
        let directory = self.db_path.parent().unwrap_or(Path::new(""));
        if name == ":memory:" || !directory.is_dir() {
            return Ok(());
        }
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let is_copy = |name: &str| name.starts_with(&start);
            if entry.file_name().to_str().is_some_and(is_copy) {
                fs::remove_file(entry.path())?;
            }
        }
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

/// Where the cookies of an origin are: all origins of a site share them.
fn cookie_partition(partition: &StoragePartitionKey) -> Result<StoragePartitionKey, StorageError> {
    let site = Site::from_origin(&partition.origin).ok_or(StorageError::OpaquePartition)?;
    let origin = Origin::parse(site.as_str()).map_err(|_| StorageError::OpaquePartition)?;
    Ok(StoragePartitionKey::new(
        partition.top_level_site.clone(),
        origin,
    ))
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
         PRAGMA secure_delete=ON;
         PRAGMA busy_timeout=5000;",
    )?;
    Ok(conn)
}

fn initialize(conn: &Connection) -> Result<(), StorageError> {
    conn.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;",
    )?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version > 2 {
        return Err(StorageError::Database(
            rusqlite::Error::InvalidParameterName("unsupported storage schema version".into()),
        ));
    }
    let health: String = conn.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
    if health != "ok" {
        return Err(StorageError::Damaged);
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
    if version < 2 {
        // No browser with the first version kept its data. Its cookies did not tell
        // for which hosts they are.
        conn.execute_batch(
            "BEGIN IMMEDIATE;
             DELETE FROM cookies;
             CREATE TABLE history (
               id INTEGER PRIMARY KEY,
               url TEXT NOT NULL UNIQUE,
               title TEXT NOT NULL,
               visited_at INTEGER NOT NULL,
               top_level_site TEXT NOT NULL
             );
             CREATE INDEX history_visited_at ON history(visited_at);
             PRAGMA user_version = 2;
             COMMIT;",
        )?;
    }
    Ok(())
}

fn is_corruption(err: &StorageError) -> bool {
    match err {
        StorageError::Damaged => true,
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

/// Part of the names of databases that could not be read.
const DAMAGED_MARK: &str = ".corrupt-";

fn quarantine_db(path: &Path) -> Result<(), StorageError> {
    if !path.exists() {
        return Ok(());
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let mut backup = path.as_os_str().to_os_string();
    backup.push(format!("{DAMAGED_MARK}{ts}"));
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
