//! The pages that the user visited. Each address is there once, with its last visit.

use aegis_core::{Site, UnixMillis};
use rusqlite::{ToSql, params, params_from_iter};
use url::Url;

use crate::{StorageError, StorageService};

/// Older visits are deleted.
const MAX_AGE: u64 = 90 * 24 * 60 * 60 * 1_000;
const MAX_VISITS: u64 = 20_000;
/// Longer addresses are not saved. Most of them hold data and not a place.
const MAX_URL_BYTES: usize = 4_096;
const MAX_TITLE_CHARS: usize = 200;
/// Words of a search. The others are ignored.
const MAX_WORDS: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: i64,
    pub url: Url,
    /// Text of the page, or empty.
    pub title: String,
    pub visited_at: UnixMillis,
}

impl StorageService {
    /// Remember a page of the web. [`Self::name_visit`] adds its title.
    pub fn record_visit(&self, url: &Url, now: UnixMillis) -> Result<(), StorageError> {
        let Some(url) = saved_url(url) else {
            return Ok(());
        };
        let Some(site) = Site::from_url(&url) else {
            return Ok(());
        };
        self.conn.execute(
            "INSERT INTO history(url, title, visited_at, top_level_site) VALUES (?1, '', ?2, ?3)
             ON CONFLICT(url) DO UPDATE SET visited_at = excluded.visited_at",
            params![url.as_str(), now.0 as i64, site.as_str()],
        )?;
        Ok(())
    }

    /// Set the title of a page that is in the history.
    pub fn name_visit(&self, url: &Url, title: &str) -> Result<(), StorageError> {
        if let Some(url) = saved_url(url) {
            let title: String = title.trim().chars().take(MAX_TITLE_CHARS).collect();
            self.conn.execute(
                "UPDATE history SET title = ?2 WHERE url = ?1 AND title <> ?2",
                params![url.as_str(), title],
            )?;
        }
        Ok(())
    }

    /// Visited pages whose address or title has all words of `search`, with the last
    /// one first.
    pub fn history(&self, search: &str, limit: usize) -> Result<Vec<HistoryEntry>, StorageError> {
        let words: Vec<String> = search
            .split_whitespace()
            .take(MAX_WORDS)
            .map(|word| {
                let word = word.replace('\\', "\\\\");
                format!("%{}%", word.replace('%', "\\%").replace('_', "\\_"))
            })
            .collect();
        let conditions: String = (1..=words.len())
            .map(|number| {
                format!(" AND (url LIKE ?{number} ESCAPE '\\' OR title LIKE ?{number} ESCAPE '\\')")
            })
            .collect();
        let mut statement = self.conn.prepare(&format!(
            "SELECT id, url, title, visited_at FROM history WHERE 1{conditions}
             ORDER BY visited_at DESC, id DESC LIMIT {limit}"
        ))?;
        let words = words.iter().map(|word| word as &dyn ToSql);
        let rows = statement.query_map(params_from_iter(words), |row| {
            Ok((
                row.get(0)?,
                row.get::<_, String>(1)?,
                row.get(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        let mut entries = Vec::new();
        for row in rows {
            let (id, url, title, visited_at) = row?;
            if let Ok(url) = Url::parse(&url) {
                entries.push(HistoryEntry {
                    id,
                    url,
                    title,
                    visited_at: UnixMillis(u64::try_from(visited_at).unwrap_or(0)),
                });
            }
        }
        Ok(entries)
    }

    pub fn delete_visit(&self, id: i64) -> Result<(), StorageError> {
        self.conn
            .execute("DELETE FROM history WHERE id = ?1", params![id])?;
        self.shrink_log();
        Ok(())
    }

    /// Delete visits that are too old, or too many.
    pub(crate) fn delete_old_visits(&self, now: UnixMillis) -> Result<(), StorageError> {
        let oldest = UnixMillis(now.0.saturating_sub(MAX_AGE));
        self.conn.execute(
            "DELETE FROM history WHERE visited_at < ?1",
            params![oldest.0 as i64],
        )?;
        self.conn.execute(
            &format!(
                "DELETE FROM history WHERE id IN (SELECT id FROM history
                 ORDER BY visited_at DESC, id DESC LIMIT -1 OFFSET {MAX_VISITS})"
            ),
            [],
        )?;
        Ok(())
    }
}

/// The address without a name and password. `None` if it is not worth saving.
fn saved_url(url: &Url) -> Option<Url> {
    let mut url = url.clone();
    if !matches!(url.scheme(), "http" | "https") || url.as_str().len() > MAX_URL_BYTES {
        return None;
    }
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    Some(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StorageConfig;

    fn storage() -> StorageService {
        StorageService::open(StorageConfig::new(":memory:")).unwrap()
    }

    fn visit(storage: &StorageService, url: &str, title: &str, now: u64) {
        let url = Url::parse(url).unwrap();
        storage.record_visit(&url, UnixMillis(now)).unwrap();
        if !title.is_empty() {
            storage.name_visit(&url, title).unwrap();
        }
    }

    fn found(storage: &StorageService, search: &str) -> Vec<String> {
        let entries = storage.history(search, 10).unwrap();
        entries.into_iter().map(|it| it.url.into()).collect()
    }

    #[test]
    fn visits_can_be_searched() {
        let storage = storage();
        visit(&storage, "https://a.example/100%25", "Berita Hari Ini", 1);
        visit(&storage, "https://b.example/x_y", "Peta", 2);
        visit(&storage, "https://me:secret@c.example/", "", 3);
        visit(&storage, "https://a.example/100%25", "", 4);
        visit(&storage, "file:///etc/passwd", "File", 5);
        visit(
            &storage,
            &format!("https://d.example/{:5000}", "x").replace(' ', "y"),
            "",
            6,
        );
        let all = [
            "https://a.example/100%25",
            "https://c.example/",
            "https://b.example/x_y",
        ];
        assert_eq!(found(&storage, " "), all);
        assert_eq!(found(&storage, "hari BERITA"), all[..1]);
        assert_eq!(found(&storage, "example 100%25"), all[..1]);
        assert_eq!(found(&storage, "x_"), all[2..]);
        assert!(found(&storage, "%_").is_empty());
        assert!(found(&storage, "peta hari").is_empty());
        assert!(found(&storage, "\\").is_empty());
        assert!(found(&storage, "secret").is_empty());

        let entries = storage.history("", 1).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, "Berita Hari Ini");
        assert_eq!(entries[0].visited_at, UnixMillis(4));
        storage.delete_visit(entries[0].id).unwrap();
        assert_eq!(found(&storage, ""), all[1..]);
    }

    #[test]
    fn old_visits_and_those_of_deleted_sites_go() {
        let storage = storage();
        visit(&storage, "https://a.example/", "", 1);
        visit(&storage, "https://www.b.example/", "", 1_000);
        visit(&storage, "https://c.example/", "", 1_000);
        storage.delete_old_visits(UnixMillis(MAX_AGE + 2)).unwrap();
        assert_eq!(found(&storage, "").len(), 2);
        let site = Site::parse("https://b.example").unwrap();
        storage.delete_site_data(&site).unwrap();
        assert_eq!(found(&storage, ""), ["https://c.example/"]);
        storage.clear_all().unwrap();
        assert!(found(&storage, "").is_empty());
    }
}
