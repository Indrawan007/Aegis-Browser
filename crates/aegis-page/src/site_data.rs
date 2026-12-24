//! What a page can store: cookies, `localStorage`, and `sessionStorage`. This is
//! the browser side, which decides by itself to which site everything belongs.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use aegis_core::{Origin, Site, StoragePartitionKey, UnixMillis, Url};
use aegis_ipc::page::{BrowserToPage, StorageArea, StorageChange};
use aegis_ipc::{decode_payload, encode_payload};
use aegis_storage::{CookieRequestContext, StorageService};

use crate::PageError;

/// Origins that one tab can keep data of, and bytes for each of them.
const MAX_ORIGINS: usize = 32;
const MAX_ORIGIN_BYTES: usize = 16 * 1024 * 1024;

/// The `sessionStorage` of a tab. It ends with the last copy of this value.
#[derive(Clone, Debug, Default)]
pub struct TabStorage(Arc<Mutex<TabData>>);

#[derive(Debug, Default)]
struct TabData {
    /// Counts all changes in the tab, so that no version comes twice.
    changes: u64,
    origins: HashMap<Origin, OriginData>,
}

#[derive(Debug, Default)]
struct OriginData {
    version: u64,
    bytes: usize,
    items: BTreeMap<String, String>,
}

impl TabStorage {
    fn lock(&self) -> MutexGuard<'_, TabData> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Delete the data of a host and those below it, or of all.
    pub fn clear(&self, host: Option<&str>) {
        self.lock().origins.retain(|origin, _| {
            let site = Site::from_origin(origin);
            host.is_some_and(|host| site.is_none_or(|site| site.host() != host))
        });
    }
}

impl TabData {
    fn version(&self, origin: &Origin) -> u64 {
        self.origins.get(origin).map_or(0, |data| data.version)
    }

    fn change(&mut self, origin: &Origin, change: StorageChange) {
        if !self.origins.contains_key(origin) && self.origins.len() >= MAX_ORIGINS {
            return;
        }
        self.changes += 1;
        // Data of the same origin that was deleted had a lower one.
        let start = self.changes << 32;
        let data = self
            .origins
            .entry(origin.clone())
            .or_insert_with(|| OriginData {
                version: start,
                ..OriginData::default()
            });
        match change {
            StorageChange::Set { key, value } => {
                let old = data.items.get(&key).map_or(0, |old| key.len() + old.len());
                let bytes = data.bytes - old + key.len() + value.len();
                if bytes > MAX_ORIGIN_BYTES {
                    return;
                }
                data.bytes = bytes;
                data.items.insert(key, value);
            }
            StorageChange::Remove { key } => {
                if let Some(old) = data.items.remove(&key) {
                    data.bytes -= key.len() + old.len();
                }
            }
            StorageChange::Clear => {
                data.items.clear();
                data.bytes = 0;
            }
        }
        data.version += 1;
    }
}

/// What one page can reach.
pub(crate) struct PageData {
    storage: Arc<Mutex<StorageService>>,
    tab: TabStorage,
    /// The address of the document, once it is known.
    url: Url,
    partition: StoragePartitionKey,
    /// If the user does not let the site keep data: what its pages would share, but
    /// only until this one ends. Most of them do not work without any storage.
    instead: Option<TabStorage>,
}

impl PageData {
    pub(crate) fn new(
        storage: &Arc<Mutex<StorageService>>,
        tab: &TabStorage,
        url: &Url,
        site: Site,
        keeps_data: bool,
    ) -> Self {
        Self {
            storage: Arc::clone(storage),
            tab: tab.clone(),
            url: url.clone(),
            partition: StoragePartitionKey::new(site, Origin::from_url(url)),
            instead: (!keeps_data).then(TabStorage::default),
        }
    }

    fn storage(&self) -> MutexGuard<'_, StorageService> {
        self.storage.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The place for an area that only exists in memory.
    fn memory(&self, area: StorageArea) -> Option<&TabStorage> {
        match area {
            StorageArea::Local => self.instead.as_ref(),
            StorageArea::Session => Some(&self.tab),
        }
    }

    pub(crate) fn cookies(&self) -> String {
        if self.instead.is_some() {
            return String::new();
        }
        let cookies = self.storage().cookie_header_for_url(
            &self.partition,
            &self.url,
            false,
            UnixMillis::now(),
            CookieRequestContext::same_site(),
        );
        cookies.ok().flatten().unwrap_or_default()
    }

    /// Store a cookie of a script, if it is a good one.
    pub(crate) fn set_cookie(&self, text: &[u8]) {
        if self.instead.is_none()
            && let Ok(text) = std::str::from_utf8(text)
        {
            let now = UnixMillis::now();
            // Pages do not learn that a cookie was refused.
            let _ = self
                .storage()
                .set_script_cookie(&self.partition, &self.url, text, now);
        }
    }

    /// The answer to a page that has a version of the data already.
    pub(crate) fn read(
        &self,
        area: StorageArea,
        known: Option<u64>,
    ) -> Result<(BrowserToPage, Vec<u8>), PageError> {
        let origin = &self.partition.origin;
        let (version, items) = match self.memory(area) {
            None => {
                let storage = self.storage();
                let version = storage.local_storage_version(&self.partition);
                if known == Some(version) {
                    return Ok((BrowserToPage::Stored { version }, Vec::new()));
                }
                let items = storage.local_storage_items(&self.partition)?;
                let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).into_owned();
                let items = items.into_iter().map(|(key, value)| (key, text(value)));
                (version, items.collect::<Vec<_>>())
            }
            Some(tab) => {
                let tab = tab.lock();
                let version = tab.version(origin);
                if known == Some(version) {
                    return Ok((BrowserToPage::Stored { version }, Vec::new()));
                }
                let items = tab.origins.get(origin).map(|data| &data.items);
                let items = items.into_iter().flatten();
                let copy = |(key, value): (&String, &String)| (key.clone(), value.clone());
                (version, items.map(copy).collect())
            }
        };
        Ok((BrowserToPage::Stored { version }, encode_payload(&items)?))
    }

    /// Change the data of the page. One that breaks the limits learns the next time
    /// that nothing happened.
    pub(crate) fn change(&self, area: StorageArea, change: &[u8]) -> Result<(), PageError> {
        let change: StorageChange = decode_payload(change)?;
        match self.memory(area) {
            Some(tab) => tab.lock().change(&self.partition.origin, change),
            None => {
                let (storage, partition) = (self.storage(), &self.partition);
                // The disk can be full, which is no reason to end the page.
                let _ = match change {
                    StorageChange::Set { key, value } => {
                        storage.local_storage_set(partition, &key, value.as_bytes())
                    }
                    StorageChange::Remove { key } => {
                        storage.local_storage_remove(partition, &key).map(drop)
                    }
                    StorageChange::Clear => storage.local_storage_clear(partition),
                };
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aegis_storage::StorageConfig;

    #[test]
    fn data_belongs_to_the_origin_and_versions_never_come_twice() {
        let storage = StorageService::open(StorageConfig::new(":memory:")).unwrap();
        let storage = Arc::new(Mutex::new(storage));
        let tab = TabStorage::default();
        let page = |url: &str| {
            let url = Url::parse(url).unwrap();
            PageData::new(&storage, &tab, &url, Site::from_url(&url).unwrap(), true)
        };
        let own = page("https://a.example/");
        let read = |page: &PageData, area, known| {
            let (message, payload) = page.read(area, known).unwrap();
            let BrowserToPage::Stored { version } = message else {
                panic!("{message:?}");
            };
            let items = (!payload.is_empty()).then(|| {
                let items: Vec<(String, String)> = decode_payload(&payload).unwrap();
                items
            });
            (version, items)
        };
        let set = |page: &PageData, area| {
            let (key, value) = ("k".to_owned(), "v".to_owned());
            let change = encode_payload(&StorageChange::Set { key, value }).unwrap();
            page.change(area, &change).unwrap();
        };
        for area in [StorageArea::Local, StorageArea::Session] {
            let (start, items) = read(&own, area, None);
            assert_eq!(items, Some(Vec::new()));
            assert_eq!(read(&own, area, Some(start)), (start, None));
            set(&own, area);
            let (first, items) = read(&own, area, Some(start));
            assert_eq!(items, Some(vec![("k".into(), "v".into())]));
            set(&own, area);
            assert_eq!(read(&own, area, Some(first + 1)), (first + 1, None));
            let other = page("https://b.a.example/");
            assert_eq!(read(&other, area, None).1, Some(Vec::new()));

            tab.clear(Some("other.example"));
            assert_eq!(read(&own, area, Some(first + 1)).1, None);
            tab.clear(Some("a.example"));
            let site = Site::parse("https://a.example").unwrap();
            storage.lock().unwrap().delete_site_data(&site).unwrap();
            let (deleted, items) = read(&own, area, Some(first + 1));
            assert_eq!(items, Some(Vec::new()));
            set(&own, area);
            set(&own, area);
            let versions = [start, first, first + 1, deleted];
            assert!(!versions.contains(&read(&own, area, None).0));
        }
        assert!(own.change(StorageArea::Local, b"\xff").is_err());
    }
}
