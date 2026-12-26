use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use aegis_core::{CachePartitionKey, Site, Url};

use crate::{HttpVersion, NetworkResponse};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CacheKey {
    partition: CachePartitionKey,
    url: String,
}

#[derive(Clone, Debug)]
struct CacheEntry {
    vary_names: Vec<String>,
    vary_values: Vec<String>,
    status: u16,
    http_version: HttpVersion,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    stored_sequence: u64,
    expires_at: SystemTime,
}

/// Partition-isolated in-memory HTTP cache.
///
/// Cache lookup always includes the authorization's cache partition key, so a
/// response cached under one top-level-site partition is never visible from
/// another.
pub(crate) struct ResponseCache {
    entries: HashMap<CacheKey, Vec<CacheEntry>>,
    next_sequence: u64,
    max_entries: usize,
    max_entry_bytes: usize,
}

impl ResponseCache {
    pub(crate) fn new(max_entries: usize, max_entry_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            next_sequence: 1,
            max_entries,
            max_entry_bytes,
        }
    }

    pub(crate) fn lookup(
        &mut self,
        partition: &CachePartitionKey,
        url: &str,
        request_headers: &[(String, String)],
    ) -> Option<NetworkResponse> {
        let key = CacheKey {
            partition: partition.clone(),
            url: url.to_owned(),
        };
        let now = SystemTime::now();
        let list = self.entries.get_mut(&key)?;
        let before = list.len();
        list.retain(|entry| now < entry.expires_at);
        let position = list.iter().position(|entry| {
            entry
                .vary_names
                .iter()
                .zip(&entry.vary_values)
                .all(|(name, expected)| header_values(request_headers, name) == *expected)
        })?;
        let _ = before;
        let entry = list[position].clone();
        Some(NetworkResponse {
            status: entry.status,
            headers: entry.headers,
            body: entry.body,
            url: url.to_owned().parse().ok()?,
            http_version: entry.http_version,
            from_cache: true,
            intercepted: false,
            redirect: None,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn store(
        &mut self,
        partition: &CachePartitionKey,
        url: &str,
        request_headers: &[(String, String)],
        status: u16,
        http_version: HttpVersion,
        headers: &[(String, String)],
        body: &[u8],
    ) {
        if status != 200 || body.len() > self.max_entry_bytes {
            return;
        }
        let lower_cache_control = header_values(headers, "cache-control").to_ascii_lowercase();
        if lower_cache_control.contains("no-store") || lower_cache_control.contains("no-cache") {
            return;
        }
        // Only responses with an explicit, positive freshness lifetime are
        // cached; absent Cache-Control means we do not guess heuristics.
        let max_age = parse_max_age(&lower_cache_control);
        let Some(seconds) = max_age.filter(|seconds| *seconds > 0) else {
            return;
        };
        let expires_at = SystemTime::now().checked_add(Duration::from_secs(seconds));
        let Some(expires_at) = expires_at else {
            return;
        };

        let vary = header_values(headers, "vary");
        let mut vary_names = Vec::new();
        for token in vary.split(',') {
            let token = token.trim().to_ascii_lowercase();
            if token.is_empty() {
                continue;
            }
            if token == "*" {
                return;
            }
            if !vary_names.contains(&token) {
                vary_names.push(token);
            }
        }
        let vary_values = vary_names
            .iter()
            .map(|name| header_values(request_headers, name))
            .collect::<Vec<_>>();

        let key = CacheKey {
            partition: partition.clone(),
            url: url.to_owned(),
        };
        let sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.saturating_add(1);
        let entry = CacheEntry {
            vary_names,
            vary_values,
            status,
            http_version,
            headers: headers.to_vec(),
            body: body.to_vec(),
            stored_sequence: sequence,
            expires_at,
        };

        let list = self.entries.entry(key).or_default();
        // Replace an entry with the same Vary signature, otherwise append.
        if let Some(existing) = list.iter_mut().find(|existing| {
            existing.vary_names == entry.vary_names && existing.vary_values == entry.vary_values
        }) {
            *existing = entry;
        } else {
            list.push(entry);
        }
        self.evict();
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }

    pub(crate) fn clear_partition(&mut self, partition: &CachePartitionKey) {
        self.entries.retain(|key, _| &key.partition != partition);
    }

    pub(crate) fn clear_site(&mut self, site: &Site) {
        // A site's responses can be cached under its own top-level
        // partitions, under other sites' partitions where it was the
        // third party, and — the common case — under another site's
        // partition when that site's page fetched this site's resource:
        // the partition origin is the page, not the resource, so only
        // the target URL names the deleted site. Deleting the site
        // forgets every entry that involves it in any of these roles.
        self.entries.retain(|key, _| {
            &key.partition.top_level_site != site
                && !Site::from_origin(&key.partition.origin)
                    .is_some_and(|origin_site| &origin_site == site)
                && !Url::parse(&key.url)
                    .ok()
                    .and_then(|url| Site::from_url(&url))
                    .is_some_and(|target_site| &target_site == site)
        });
    }

    fn evict(&mut self) {
        loop {
            let total: usize = self.entries.values().map(Vec::len).sum();
            if total <= self.max_entries {
                break;
            }
            let oldest = self
                .entries
                .iter()
                .flat_map(|(key, entries)| {
                    entries
                        .iter()
                        .map(move |entry| (key.clone(), entry.stored_sequence))
                })
                .min_by_key(|(_, sequence)| *sequence);
            let Some((key, sequence)) = oldest else {
                break;
            };
            if let Some(entries) = self.entries.get_mut(&key) {
                entries.retain(|entry| entry.stored_sequence != sequence);
                if entries.is_empty() {
                    self.entries.remove(&key);
                }
            }
        }
    }
}

/// Whether request headers ask to bypass cached responses.
pub(crate) fn request_bypasses_cache(request_headers: &[(String, String)]) -> bool {
    let cache_control = header_values(request_headers, "cache-control").to_ascii_lowercase();
    let pragma = header_values(request_headers, "pragma").to_ascii_lowercase();
    cache_control.contains("no-cache")
        || cache_control.contains("no-store")
        || pragma.split(',').any(|token| token.trim() == "no-cache")
}

/// Case-insensitive lookup joining repeated header values with `, `.
pub(crate) fn header_values(headers: &[(String, String)], name: &str) -> String {
    headers
        .iter()
        .filter(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn parse_max_age(cache_control: &str) -> Option<u64> {
    for directive in cache_control.split(',') {
        let directive = directive.trim();
        let Some(value) = directive.strip_prefix("max-age=") else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        if let Ok(seconds) = value.parse::<u64>() {
            return Some(seconds);
        }
    }
    None
}
