//! The pages that the user can go back and forward to.

use aegis_core::Url;

/// Older pages are forgotten.
const MAX_ENTRIES: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub url: Url,
    /// The part of the page that the user looked at last.
    pub scroll: (u32, u32),
}

/// What to do with the history once a page is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Add a page after the current one.
    New,
    Back,
    Forward,
    /// Load the current page again.
    Reload,
}

#[derive(Debug, Default)]
pub struct History {
    entries: Vec<Entry>,
    current: usize,
}

impl History {
    pub fn current(&self) -> Option<&Entry> {
        self.entries.get(self.current)
    }

    pub fn current_mut(&mut self) -> Option<&mut Entry> {
        self.entries.get_mut(self.current)
    }

    /// The page that a step leads to. `New` has none.
    pub fn target(&self, step: Step) -> Option<&Entry> {
        self.entries.get(match step {
            Step::New => return None,
            Step::Back => self.current.checked_sub(1)?,
            Step::Forward => self.current + 1,
            Step::Reload => self.current,
        })
    }

    /// Go a step. `url` is where it led in the end.
    pub fn take(&mut self, step: Step, url: Url) {
        if self.target(step).is_none() {
            // There is nothing after a new page.
            self.entries.truncate(self.current + 1);
            self.entries.push(Entry {
                url,
                scroll: (0, 0),
            });
            if self.entries.len() > MAX_ENTRIES {
                self.entries.remove(0);
            }
            self.current = self.entries.len() - 1;
            return;
        }
        match step {
            Step::Back => self.current -= 1,
            Step::Forward => self.current += 1,
            Step::New | Step::Reload => {}
        }
        if let Some(entry) = self.current_mut() {
            entry.url = url;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(path: &str) -> Url {
        Url::parse(&format!("https://a.example/{path}")).unwrap()
    }

    fn paths(history: &History) -> Vec<&str> {
        history.entries.iter().map(|it| it.url.path()).collect()
    }

    #[test]
    fn steps_lead_back_and_forward() {
        let mut history = History::default();
        assert_eq!(history.target(Step::Back), None);
        assert_eq!(history.target(Step::Reload), None);
        for path in ["1", "2", "3"] {
            history.take(Step::New, url(path));
        }
        assert_eq!(history.target(Step::Forward), None);
        let back = history.target(Step::Back).unwrap().url.clone();
        assert_eq!(back, url("2"));
        history.take(Step::Back, back);
        history.current_mut().unwrap().scroll = (0, 70);
        history.take(Step::Back, url("1"));
        history.take(Step::Forward, url("2"));
        assert_eq!(history.current().unwrap().scroll, (0, 70));
        assert_eq!(paths(&history), ["/1", "/2", "/3"]);
        // A new page takes the place of those that came afterwards.
        history.take(Step::New, url("4"));
        assert_eq!(paths(&history), ["/1", "/2", "/4"]);
        history.take(Step::Reload, url("5"));
        assert_eq!(paths(&history), ["/1", "/2", "/5"]);
    }

    #[test]
    fn old_pages_are_forgotten() {
        let mut history = History::default();
        for number in 0..MAX_ENTRIES + 5 {
            history.take(Step::New, url(&number.to_string()));
        }
        assert_eq!(history.entries.len(), MAX_ENTRIES);
        assert_eq!(history.current().unwrap().url, url("504"));
        assert_eq!(history.target(Step::Forward), None);
    }
}
