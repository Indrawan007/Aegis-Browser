//! What the user or a script did to form controls, and which element gets the
//! keys. The attributes of the markup only tell the state at first.

use crate::dirty::DirtyFlags;
use crate::{Document, NodeId};

/// Options of a list that are looked at. More do not help anybody.
const MAX_OPTIONS: usize = 10_000;

/// How the user works with a form control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlKind {
    /// One line of text.
    Text,
    /// One line of text that nobody should see.
    Password,
    /// Several lines of text.
    TextArea,
    Checkbox,
    Radio,
    /// An `<input>` with a label; `<button>` elements have content instead.
    Button,
    /// A list that shows one option.
    Select,
    Hidden,
}

impl ControlKind {
    #[must_use]
    pub const fn has_text(self) -> bool {
        matches!(self, Self::Text | Self::Password | Self::TextArea)
    }

    #[must_use]
    pub const fn is_toggle(self) -> bool {
        matches!(self, Self::Checkbox | Self::Radio)
    }
}

/// Places in the text of a control, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextSelection {
    /// Where the selection began.
    pub anchor: usize,
    /// Where the text cursor is.
    pub cursor: usize,
}

impl TextSelection {
    #[must_use]
    pub const fn at(place: usize) -> Self {
        Self {
            anchor: place,
            cursor: place,
        }
    }

    #[must_use]
    pub fn start(self) -> usize {
        self.anchor.min(self.cursor)
    }

    #[must_use]
    pub fn end(self) -> usize {
        self.anchor.max(self.cursor)
    }

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.anchor == self.cursor
    }
}

/// `None` means that the markup decides.
#[derive(Clone, Debug, Default)]
pub(crate) struct ControlState {
    text: Option<String>,
    is_checked: Option<bool>,
    selection: Option<TextSelection>,
    scroll: (f32, f32),
}

/// The element that gets the keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Focus {
    pub node: NodeId,
    /// The user came here with the keyboard, and has to see where that is.
    pub by_keyboard: bool,
}

impl Document {
    fn flag(&self, node: NodeId, name: &str) -> bool {
        self.attribute(node, name).is_ok_and(|it| it.is_some())
    }

    fn text_attribute(&self, node: NodeId, name: &str) -> Option<&str> {
        self.attribute(node, name).ok().flatten()
    }

    /// `None` for everything that is no form control, or has ordinary content.
    #[must_use]
    pub fn control_kind(&self, node: NodeId) -> Option<ControlKind> {
        Some(match self.tag_name(node).ok()? {
            "textarea" => ControlKind::TextArea,
            "select" => {
                let size = self.text_attribute(node, "size");
                let rows = size.and_then(|size| size.trim().parse::<u32>().ok());
                if self.flag(node, "multiple") || rows.is_some_and(|rows| rows > 1) {
                    // All options are visible.
                    return None;
                }
                ControlKind::Select
            }
            "input" => {
                let kind = self.text_attribute(node, "type").unwrap_or_default();
                match kind.to_ascii_lowercase().as_str() {
                    "password" => ControlKind::Password,
                    "checkbox" => ControlKind::Checkbox,
                    "radio" => ControlKind::Radio,
                    "hidden" => ControlKind::Hidden,
                    "submit" | "reset" | "button" | "image" | "file" => ControlKind::Button,
                    _ => ControlKind::Text,
                }
            }
            _ => return None,
        })
    }

    /// The text that a control shows and sends, or the label of a button.
    #[must_use]
    pub fn control_text(&self, node: NodeId) -> String {
        let Some(kind) = self.control_kind(node) else {
            return String::new();
        };
        if kind == ControlKind::Select {
            let option = self.selected_options(node).into_iter().next();
            return option.map_or_else(String::new, |option| self.option_label(option));
        }
        let state = self
            .controls
            .get(&node)
            .and_then(|state| state.text.clone());
        if let Some(text) = state {
            return text;
        }
        if kind == ControlKind::TextArea {
            let text = self.text_content(node).unwrap_or_default();
            return clean_text(&text, true);
        }
        let label = match (
            self.text_attribute(node, "value"),
            self.text_attribute(node, "type").unwrap_or_default(),
        ) {
            (_, kind) if kind.eq_ignore_ascii_case("file") => "Choose file",
            (_, kind) if kind.eq_ignore_ascii_case("image") => {
                self.text_attribute(node, "alt").unwrap_or("Submit")
            }
            (Some(value), _) => value,
            (None, kind) if kind.eq_ignore_ascii_case("submit") => "Submit",
            (None, kind) if kind.eq_ignore_ascii_case("reset") => "Reset",
            _ => "",
        };
        clean_text(label, false)
    }

    /// Replace the text of a control. The text cursor goes to its end.
    pub fn set_control_text(&mut self, node: NodeId, text: &str) {
        let Some(kind) = self.control_kind(node) else {
            return;
        };
        let text = clean_text(text, kind == ControlKind::TextArea);
        let before = self.control_text(node);
        let state = self.controls.entry(node).or_default();
        if before != text {
            state.selection = Some(TextSelection::at(text.len()));
        }
        // Even the same text does not follow the markup any more.
        let is_empty = text.is_empty();
        let changed = before != text;
        state.text = Some(text);
        if changed {
            // Only `:placeholder-shown` depends on the text.
            let flags = if !kind.has_text() || before.is_empty() || is_empty {
                DirtyFlags::ALL
            } else {
                DirtyFlags::PAINT
            };
            self.mark_dirty(node, flags);
        }
    }

    /// Forget everything that happened to a control since it was made.
    pub fn reset_control(&mut self, node: NodeId) {
        if self.controls.remove(&node).is_some() {
            self.mark_dirty(node, DirtyFlags::ALL);
        }
    }

    /// Give `copy` the state of `node`.
    pub fn copy_control(&mut self, node: NodeId, copy: NodeId) {
        if let Some(state) = self.controls.get(&node).cloned() {
            self.controls.insert(copy, state);
        }
    }

    /// The selected part of the text of a control. New ones have the cursor at
    /// the end.
    #[must_use]
    pub fn text_selection(&self, node: NodeId) -> TextSelection {
        let text = self.control_text(node);
        let selection = self.controls.get(&node).and_then(|state| state.selection);
        let selection = selection.unwrap_or(TextSelection::at(text.len()));
        TextSelection {
            anchor: text.floor_char_boundary(selection.anchor),
            cursor: text.floor_char_boundary(selection.cursor),
        }
    }

    /// How far the text of a control is scrolled to the left and up.
    #[must_use]
    pub fn control_scroll(&self, node: NodeId) -> (f32, f32) {
        let state = self.controls.get(&node);
        state.map_or((0.0, 0.0), |state| state.scroll)
    }

    /// Scroll the text of a control. This is a part of painting, so it does not
    /// ask for another frame.
    pub fn set_control_scroll(&mut self, node: NodeId, scroll: (f32, f32)) {
        if self.control_scroll(node) != scroll {
            self.controls.entry(node).or_default().scroll = scroll;
        }
    }

    pub fn set_text_selection(&mut self, node: NodeId, selection: TextSelection) {
        if self.control_kind(node).is_none_or(|kind| !kind.has_text())
            || self.text_selection(node) == selection
        {
            return;
        }
        self.controls.entry(node).or_default().selection = Some(selection);
        self.mark_dirty(node, DirtyFlags::PAINT);
    }

    /// Whether a checkbox or a radio button is on, or an option is selected.
    #[must_use]
    pub fn is_checked(&self, node: NodeId) -> bool {
        if self.tag_name(node) == Ok("option") {
            return match self.select_of(node) {
                Some(select) => self.selected_options(select).contains(&node),
                None => self.is_option_marked(node),
            };
        }
        let is_toggle = self.control_kind(node).is_some_and(ControlKind::is_toggle);
        let state = self.controls.get(&node).and_then(|state| state.is_checked);
        is_toggle && state.unwrap_or_else(|| self.flag(node, "checked"))
    }

    /// Turn a checkbox or a radio button on or off, or select an option. This
    /// does not touch the others of a group.
    pub fn set_checked(&mut self, node: NodeId, is_checked: bool) {
        let before = self.is_checked(node);
        self.controls.entry(node).or_default().is_checked = Some(is_checked);
        if before != is_checked || self.tag_name(node) == Ok("option") {
            self.mark_dirty(node, DirtyFlags::ALL);
        }
    }

    fn is_option_marked(&self, option: NodeId) -> bool {
        let state = self.controls.get(&option).and_then(|it| it.is_checked);
        state.unwrap_or_else(|| self.flag(option, "selected"))
    }

    /// The list that an option belongs to.
    #[must_use]
    pub fn select_of(&self, option: NodeId) -> Option<NodeId> {
        self.ancestors(option)
            .ok()?
            .find(|&ancestor| self.tag_name(ancestor) == Ok("select"))
    }

    #[must_use]
    pub fn options(&self, select: NodeId) -> Vec<NodeId> {
        let nodes = self.descendants(select).into_iter().flatten();
        nodes
            .filter(|&node| self.tag_name(node) == Ok("option"))
            .take(MAX_OPTIONS)
            .collect()
    }

    /// The selected options of a list. One that shows a single option always has
    /// one, if it can.
    #[must_use]
    pub fn selected_options(&self, select: NodeId) -> Vec<NodeId> {
        let options = self.options(select);
        let marked = options.iter().copied();
        let marked: Vec<NodeId> = marked.filter(|&it| self.is_option_marked(it)).collect();
        if self.flag(select, "multiple") {
            return marked;
        }
        // A script can select none.
        let was_changed = options.iter().any(|option| {
            self.controls
                .get(option)
                .is_some_and(|it| it.is_checked.is_some())
        });
        let is_dropdown = self.control_kind(select) == Some(ControlKind::Select);
        let last = marked.last().copied();
        last.or_else(|| {
            let mut options = options.into_iter();
            (is_dropdown && !was_changed)
                .then(|| options.find(|&option| !self.is_disabled(option)))
                .flatten()
        })
        .into_iter()
        .collect()
    }

    /// Select only this option of a list, or none.
    pub fn select_option(&mut self, select: NodeId, option: Option<NodeId>) {
        for other in self.options(select) {
            self.set_checked(other, Some(other) == option);
        }
    }

    /// The text of an option in one line.
    #[must_use]
    pub fn option_label(&self, option: NodeId) -> String {
        let label = self.text_attribute(option, "label");
        let label = label.filter(|label| !label.is_empty()).map(str::to_owned);
        let label = label.unwrap_or_else(|| self.text_content(option).unwrap_or_default());
        label.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Whether the user cannot use a control.
    #[must_use]
    pub fn is_disabled(&self, node: NodeId) -> bool {
        let Ok(tag) = self.tag_name(node) else {
            return false;
        };
        let group = match tag {
            "button" | "input" | "select" | "textarea" | "fieldset" => "fieldset",
            "option" | "optgroup" => "optgroup",
            _ => return false,
        };
        let is_inside = |ancestor| self.tag_name(ancestor) == Ok(group);
        self.flag(node, "disabled")
            || self
                .ancestors(node)
                .into_iter()
                .flatten()
                .any(|ancestor| is_inside(ancestor) && self.flag(ancestor, "disabled"))
    }

    /// Whether the user can change the text of a control.
    #[must_use]
    pub fn is_editable(&self, node: NodeId) -> bool {
        self.control_kind(node).is_some_and(ControlKind::has_text)
            && !self.is_disabled(node)
            && !self.flag(node, "readonly")
    }

    /// Whether an element can get the keys.
    #[must_use]
    pub fn is_focusable(&self, node: NodeId) -> bool {
        let Ok(tag) = self.tag_name(node) else {
            return false;
        };
        if self.is_disabled(node) || self.control_kind(node) == Some(ControlKind::Hidden) {
            return false;
        }
        match tag {
            "button" | "input" | "select" | "textarea" | "summary" => true,
            "a" | "area" if self.flag(node, "href") => true,
            _ => self.tab_index(node).is_some(),
        }
    }

    fn tab_index(&self, node: NodeId) -> Option<i32> {
        self.text_attribute(node, "tabindex")?.trim().parse().ok()
    }

    /// Whether the Tab key leads to an element.
    #[must_use]
    pub fn is_tab_stop(&self, node: NodeId) -> bool {
        self.is_focusable(node) && self.tab_index(node).is_none_or(|index| index >= 0)
    }

    /// The element that gets the keys, if one was chosen.
    #[must_use]
    pub fn focus(&self) -> Option<Focus> {
        self.focus.filter(|focus| {
            let mut ancestors = self.ancestors(focus.node).into_iter().flatten();
            ancestors.any(|ancestor| ancestor == self.root())
        })
    }

    pub fn set_focus(&mut self, focus: Option<Focus>) {
        let before = std::mem::replace(&mut self.focus, focus);
        if before != focus {
            for focus in [before, focus].into_iter().flatten() {
                self.mark_dirty(focus.node, DirtyFlags::ALL);
            }
        }
    }
}

/// Text with one kind of line end, or none if it has to fit in one line.
fn clean_text(text: &str, has_lines: bool) -> String {
    if !text.contains(['\r', '\n']) {
        return text.to_owned();
    }
    if has_lines {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text.replace(['\r', '\n'], "")
    }
}
