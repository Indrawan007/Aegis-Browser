//! The pages that the user can go back and forward to.

use aegis_core::Url;

/// Older pages are forgotten.
const MAX_ENTRIES: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub url: Url,
    /// The part of the page that the user looked at last.
    pub scroll: (u32, u32),
    /// Number of the document that had the address. The user can go to other
    /// addresses of the document in the window without loading it again.
    pub document: u64,
}

/// What to do with the history once a page is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Add a page after the current one.
    New,
    /// Go this many pages forward, or back if it is negative.
    By(i32),
}

impl Step {
    pub const BACK: Self = Self::By(-1);
    pub const FORWARD: Self = Self::By(1);
    /// Load the current page again, or another one in its place.
    pub const RELOAD: Self = Self::By(0);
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

    /// The highest number that a document of these pages has.
    pub fn last_document(&self) -> u64 {
        let documents = self.entries.iter().map(|entry| entry.document);
        documents.max().unwrap_or_default()
    }

    pub fn current_mut(&mut self) -> Option<&mut Entry> {
        self.entries.get_mut(self.current)
    }

    fn position(&self, step: Step) -> Option<usize> {
        let Step::By(count) = step else {
            return None;
        };
        let position = self.current.checked_add_signed(count as isize)?;
        (position < self.entries.len()).then_some(position)
    }

    /// The page that a step leads to. `New` has none.
    pub fn target(&self, step: Step) -> Option<&Entry> {
        self.entries.get(self.position(step)?)
    }

    /// Go a step. `url` is where it led in the end, `document` the number of the
    /// document there.
    pub fn take(&mut self, step: Step, url: Url, document: u64) {
        if let Some(position) = self.position(step) {
            self.current = position;
            let entry = &mut self.entries[position];
            entry.url = url;
            entry.document = document;
            return;
        }
        // There is nothing after a new page.
        self.entries.truncate(self.current + 1);
        self.entries.push(Entry {
            url,
            scroll: (0, 0),
            document,
        });
        if self.entries.len() > MAX_ENTRIES {
            self.entries.remove(0);
        }
        self.current = self.entries.len() - 1;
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
        assert_eq!(history.target(Step::BACK), None);
        assert_eq!(history.target(Step::RELOAD), None);
        for path in ["1", "2", "3"] {
            history.take(Step::New, url(path), 1);
        }
        assert_eq!(history.target(Step::FORWARD), None);
        let back = history.target(Step::BACK).unwrap().url.clone();
        assert_eq!(back, url("2"));
        history.take(Step::BACK, back, 1);
        history.current_mut().unwrap().scroll = (0, 70);
        history.take(Step::BACK, url("1"), 2);
        history.take(Step::FORWARD, url("2"), 2);
        assert_eq!(history.current().unwrap().scroll, (0, 70));
        assert_eq!(paths(&history), ["/1", "/2", "/3"]);
        // A new page takes the place of those that came afterwards.
        history.take(Step::New, url("4"), 2);
        assert_eq!(paths(&history), ["/1", "/2", "/4"]);
        history.take(Step::RELOAD, url("5"), 2);
        assert_eq!(paths(&history), ["/1", "/2", "/5"]);
        // Scripts can go several steps at once, but not further than the user.
        assert_eq!(history.target(Step::By(-3)), None);
        assert_eq!(history.target(Step::By(i32::MIN)), None);
        history.take(Step::By(-2), url("1"), 2);
        assert_eq!(history.target(Step::By(2)).unwrap().url, url("5"));
        assert_eq!(history.target(Step::By(3)), None);
    }

    #[test]
    fn old_pages_are_forgotten() {
        let mut history = History::default();
        for number in 0..MAX_ENTRIES + 5 {
            history.take(Step::New, url(&number.to_string()), 0);
        }
        assert_eq!(history.entries.len(), MAX_ENTRIES);
        assert_eq!(history.current().unwrap().url, url("504"));
        assert_eq!(history.target(Step::FORWARD), None);
    }
}
