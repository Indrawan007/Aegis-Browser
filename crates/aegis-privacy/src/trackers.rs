//! Which addresses belong to trackers.

use std::collections::HashMap;

use url::Url;

/// Rules that come with Aegis. The file describes its format.
const BUNDLED: &str = include_str!("trackers.txt");

#[derive(Clone, Debug, PartialEq, Eq)]
enum Rule {
    Allow,
    Block,
    /// Block only paths that start with one of these.
    BlockPaths(Vec<String>),
}

/// Domains of trackers. Each rule counts for the subdomains too, unless one of
/// them has its own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackerList {
    rules: HashMap<String, Rule>,
}

impl TrackerList {
    /// The list that comes with Aegis.
    #[must_use]
    pub fn bundled() -> Self {
        let mut list = Self::default();
        for line in BUNDLED.lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some(start) = line.find('/') else {
                list.rules.insert(line.to_owned(), Rule::Block);
                continue;
            };
            let (domain, path) = line.split_at(start);
            let rule = list
                .rules
                .entry(domain.to_owned())
                .or_insert_with(|| Rule::BlockPaths(Vec::new()));
            if let Rule::BlockPaths(paths) = rule {
                paths.push(path.to_owned());
            }
        }
        list
    }

    /// Block a domain and all of its subdomains.
    pub fn block(&mut self, domain: &str) {
        self.set(domain, Rule::Block);
    }

    /// Never treat a domain or one of its subdomains as a tracker.
    pub fn allow(&mut self, domain: &str) {
        self.set(domain, Rule::Allow);
    }

    /// The new rule replaces those of subdomains.
    fn set(&mut self, domain: &str, rule: Rule) {
        let domain = normalize_domain(domain);
        if domain.is_empty() {
            return;
        }
        let end = format!(".{domain}");
        self.rules.retain(|other, _| !other.ends_with(&end));
        self.rules.insert(domain, rule);
    }

    /// Whether an address belongs to a tracker.
    #[must_use]
    pub fn contains(&self, url: &Url) -> bool {
        let Some(host) = url.host_str() else {
            return false;
        };
        let host = normalize_domain(host);
        let mut domain = host.as_str();
        loop {
            match self.rules.get(domain) {
                Some(Rule::Allow) => return false,
                Some(Rule::Block) => return true,
                Some(Rule::BlockPaths(paths))
                    if paths.iter().any(|start| is_below(url.path(), start)) =>
                {
                    return true;
                }
                _ => {}
            }
            match domain.split_once('.') {
                Some((_, parent)) => domain = parent,
                None => return false,
            }
        }
    }
}

/// Whether `path` is `start` or something in it: `/tr` has `/tr/`, but not
/// `/travel`.
fn is_below(path: &str, start: &str) -> bool {
    path.strip_prefix(start)
        .is_some_and(|rest| rest.is_empty() || start.ends_with('/') || rest.starts_with('/'))
}

pub(crate) fn normalize_domain(value: &str) -> String {
    value.trim().trim_matches('.').to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(list: &TrackerList, cases: &[(&str, bool)]) {
        for (url, expected) in cases {
            let url = Url::parse(url).unwrap();
            assert_eq!(list.contains(&url), *expected, "{url}");
        }
    }

    #[test]
    fn bundled_rules_block_trackers_and_nothing_else() {
        check(
            &TrackerList::bundled(),
            &[
                ("https://www.google-analytics.com/analytics.js", true),
                ("https://google-analytics.com./collect", true),
                ("https://notgoogle-analytics.com/", false),
                ("https://stats.g.doubleclick.net/j/collect", true),
                ("https://cdn.usefathom.com/script.js", true),
                ("https://www.facebook.com/tr?id=1&ev=PageView", true),
                ("https://www.facebook.com/tr/", true),
                ("https://www.facebook.com/travel", false),
                ("https://connect.facebook.net/en_US/fbevents.js", true),
                ("https://connect.facebook.net/en_US/sdk.js", false),
                ("https://www.google.com/pagead/1p-user-list/1/", true),
                ("https://www.google.com/recaptcha/api.js", false),
                ("https://fonts.googleapis.com/css2", false),
                ("https://yandex.ru/", false),
                ("https://127.0.0.1/", false),
            ],
        );
    }

    #[test]
    fn users_can_change_the_list() {
        let mut list = TrackerList::bundled();
        list.block(" .Tracker.Example. ");
        list.block("");
        list.allow("facebook.com");
        list.allow("yandex.ru");
        list.allow("good.tracker.example");
        let good = "https://good.tracker.example/";
        check(
            &list,
            &[
                ("https://tracker.example/", true),
                ("https://a.b.tracker.example/", true),
                (good, false),
                ("https://www.facebook.com/tr", false),
                ("https://mc.yandex.ru/metrika/tag.js", false),
                ("https://hotjar.com/", true),
            ],
        );
        list.block("tracker.example");
        check(&list, &[(good, true)]);
    }
}
