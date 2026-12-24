//! The order of the tabs, and which one is visible.

#[derive(Debug)]
struct Entry<T> {
    id: u64,
    /// The tab that opened this one.
    opener: Option<u64>,
    content: T,
}

/// The tabs of a window. There is at least one.
#[derive(Debug)]
pub struct TabList<T> {
    entries: Vec<Entry<T>>,
    active: usize,
    last_id: u64,
    /// The tab to go back to if the visible one closes, until the user selects
    /// another one.
    previous: Option<u64>,
}

impl<T> TabList<T> {
    /// A list with one tab. `make` gets a number that no other tab ever has.
    pub fn new(make: impl FnOnce(u64) -> T) -> Self {
        let entry = Entry {
            id: 1,
            opener: None,
            content: make(1),
        };
        Self {
            entries: vec![entry],
            active: 0,
            last_id: 1,
            previous: None,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn active(&self) -> &T {
        &self.entries[self.active].content
    }

    pub fn active_mut(&mut self) -> &mut T {
        &mut self.entries[self.active].content
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.entries.iter().map(|entry| &entry.content)
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.entries.iter_mut().map(|entry| &mut entry.content)
    }

    fn position(&self, id: u64) -> Option<usize> {
        self.entries.iter().position(|entry| entry.id == id)
    }

    /// Add a tab and show it.
    pub fn add(&mut self, index: usize, make: impl FnOnce(u64) -> T) {
        self.insert(index, None, make);
        self.select(index);
    }

    /// Add a tab that another one opened: next to it, after those that it opened
    /// before.
    pub fn add_from(&mut self, opener: usize, is_behind: bool, make: impl FnOnce(u64) -> T) {
        let Some(opener) = self.entries.get(opener).map(|entry| entry.id) else {
            return;
        };
        let first = self.position(opener).map_or(0, |index| index + 1);
        let others = self.entries[first..].iter();
        let count = others.take_while(|it| it.opener == Some(opener)).count();
        let index = first + count;
        self.insert(index, Some(opener), make);
        if !is_behind {
            let previous = self.entries[self.active].id;
            self.active = index;
            self.previous = Some(previous);
        }
    }

    fn insert(&mut self, index: usize, opener: Option<u64>, make: impl FnOnce(u64) -> T) {
        let index = index.min(self.entries.len());
        self.last_id += 1;
        let entry = Entry {
            id: self.last_id,
            opener,
            content: make(self.last_id),
        };
        self.entries.insert(index, entry);
        if index <= self.active {
            self.active += 1;
        }
    }

    pub fn select(&mut self, index: usize) {
        if index < self.entries.len() && index != self.active {
            self.active = index;
            self.previous = None;
        }
    }

    /// Go to the next tab, or with `is_back` to the one before. The first one comes
    /// after the last one.
    pub fn step(&mut self, is_back: bool) {
        let count = self.entries.len();
        let distance = if is_back { count - 1 } else { 1 };
        self.select((self.active + distance) % count);
    }

    /// Remove a tab. Returns `None` if there is no such tab or if it is the last
    /// one, which stays.
    pub fn close(&mut self, index: usize) -> Option<T> {
        if index >= self.entries.len() || self.entries.len() == 1 {
            return None;
        }
        let entry = self.entries.remove(index);
        if index < self.active {
            self.active -= 1;
        } else if index == self.active {
            let previous = self.previous.take().and_then(|id| self.position(id));
            // The one that took its place, or the last one.
            self.active = previous.unwrap_or(index).min(self.entries.len() - 1);
        }
        Some(entry.content)
    }

    /// Move a tab to another place.
    pub fn move_to(&mut self, from: usize, to: usize) {
        if from >= self.entries.len() || to >= self.entries.len() {
            return;
        }
        let active = self.entries[self.active].id;
        let entry = self.entries.remove(from);
        self.entries.insert(to, entry);
        self.active = self.position(active).unwrap_or_default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tabs in their order, the visible one in brackets.
    fn order(tabs: &TabList<char>) -> String {
        let name = |(index, name): (usize, &char)| {
            if index == tabs.active_index() {
                format!("[{name}]")
            } else {
                name.to_string()
            }
        };
        tabs.iter().enumerate().map(name).collect()
    }

    #[test]
    fn tabs_open_next_to_the_one_with_the_link() {
        let mut tabs = TabList::new(|_| 'a');
        tabs.add(1, |_| 'b');
        assert_eq!(order(&tabs), "a[b]");
        tabs.select(0);
        for name in ['1', '2'] {
            tabs.add_from(0, true, |_| name);
        }
        assert_eq!(order(&tabs), "[a]12b");
        tabs.add_from(0, false, |_| '3');
        assert_eq!(order(&tabs), "a12[3]b");
        // A hidden tab can open one too.
        tabs.add_from(1, true, |_| 'x');
        assert_eq!(order(&tabs), "a1x2[3]b");
        tabs.add_from(9, true, |_| 'y');
        assert_eq!(order(&tabs), "a1x2[3]b");
    }

    #[test]
    fn closing_goes_back_to_the_link_or_to_a_neighbor() {
        let mut tabs = TabList::new(|_| 'a');
        for name in ['b', 'c', 'd'] {
            tabs.add(tabs.len(), |_| name);
        }
        tabs.select(0);
        tabs.add_from(0, false, |_| '1');
        assert_eq!(order(&tabs), "a[1]bcd");
        assert_eq!(tabs.close(1), Some('1'));
        assert_eq!(order(&tabs), "[a]bcd");
        // Not after the user went somewhere else.
        tabs.add_from(0, false, |_| '1');
        tabs.select(3);
        assert_eq!(tabs.close(3), Some('c'));
        assert_eq!(order(&tabs), "a1b[d]");
        assert_eq!(tabs.close(3), Some('d'));
        assert_eq!(tabs.close(0), Some('a'));
        assert_eq!(order(&tabs), "1[b]");
        assert_eq!(tabs.close(7), None);
        assert_eq!(tabs.close(0), Some('1'));
        assert_eq!(tabs.close(0), None);
        assert_eq!(order(&tabs), "[b]");
        // Also if the tab with the link is gone.
        tabs.add_from(0, false, |_| '1');
        tabs.add(2, |_| 'c');
        tabs.select(1);
        tabs.add_from(1, false, |_| '2');
        tabs.close(1);
        assert_eq!(order(&tabs), "b[2]c");
        tabs.close(1);
        assert_eq!(order(&tabs), "b[c]");
    }

    #[test]
    fn the_visible_tab_stays_visible_when_others_move() {
        let mut tabs = TabList::new(|_| 'a');
        for name in ['b', 'c'] {
            tabs.add(tabs.len(), |_| name);
        }
        tabs.step(false);
        assert_eq!(order(&tabs), "[a]bc");
        tabs.step(true);
        assert_eq!(order(&tabs), "ab[c]");
        tabs.move_to(2, 0);
        assert_eq!(order(&tabs), "[c]ab");
        tabs.move_to(1, 2);
        assert_eq!(order(&tabs), "[c]ba");
        tabs.move_to(1, 0);
        assert_eq!(order(&tabs), "b[c]a");
        tabs.move_to(0, 3);
        assert_eq!(order(&tabs), "b[c]a");
        tabs.add(0, |_| 'x');
        assert_eq!(order(&tabs), "[x]bca");
        let mut numbers = Vec::new();
        tabs.add(0, |id| {
            numbers.push(id);
            'y'
        });
        assert_eq!(numbers, [5]);
    }
}
