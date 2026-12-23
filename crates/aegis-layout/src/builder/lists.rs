//! Bullets and numbers of list items.

use aegis_core::Rect;
use aegis_dom::NodeId;
use aegis_style::{ComputedStyle, Display, ListStyleType};

use super::{Builder, finite_nonneg};
use crate::error::LayoutError;
use crate::tree::{BoxKind, LayoutBoxId};

impl Builder<'_> {
    /// Add the marker of a list item, next to the start of its first line. Returns
    /// the content height, as an empty item is still one line high.
    pub(super) fn add_list_marker(
        &mut self,
        item: LayoutBoxId,
        element: NodeId,
        style: &ComputedStyle,
        content: Rect,
        content_height: f32,
    ) -> Result<f32, LayoutError> {
        let Some(mut text) = self.marker_text(element, style.list_style_type)? else {
            return Ok(content_height);
        };
        let rtl = style.direction.is_rtl();
        if rtl && text.ends_with('.') {
            // The period follows on the left.
            text.pop();
            text.insert(0, '.');
        }
        let metrics = self.measure(&text, style);
        let gap = match style.list_style_type {
            ListStyleType::Disc | ListStyleType::Circle | ListStyleType::Square => {
                style.font_size * 0.5
            }
            _ => self.measure(" ", style).width,
        };
        let baseline = self
            .first_baseline(item)?
            .unwrap_or(content.y + metrics.ascent);
        let marker = self.alloc_box(BoxKind::Text, Some(element))?;
        let gap = finite_nonneg(gap);
        // It stays next to the line if that starts beside a floating box.
        let top = baseline - metrics.ascent;
        let (left, right) =
            self.floats
                .bounds(top, metrics.line_height, content.x, content.right());
        let x = if rtl {
            right + gap
        } else {
            left - gap - metrics.width
        };
        let rect = Rect::new(
            x,
            top,
            metrics.width,
            metrics.line_height,
        );
        let marker_box = self.box_mut(marker)?;
        marker_box.rect = rect;
        marker_box.content_rect = rect;
        marker_box.text = Some(text);
        marker_box.baseline = baseline;
        self.box_mut(item)?.children.push(marker);
        Ok(if content_height > 0.0 {
            content_height
        } else {
            metrics.line_height
        })
    }

    /// The baseline of the first text inside a box.
    pub(super) fn first_baseline(&self, id: LayoutBoxId) -> Result<Option<f32>, LayoutError> {
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            let current = self.box_ref(id)?;
            if current.floating {
                continue;
            }
            if current.kind == BoxKind::Text {
                return Ok(Some(current.baseline));
            }
            stack.extend(current.children.iter().rev());
        }
        Ok(None)
    }

    fn marker_text(
        &mut self,
        element: NodeId,
        style: ListStyleType,
    ) -> Result<Option<String>, LayoutError> {
        let format: fn(i32) -> Option<String> = match style {
            ListStyleType::None => return Ok(None),
            ListStyleType::Disc => return Ok(Some("\u{2022}".to_owned())),
            ListStyleType::Circle => return Ok(Some("\u{25e6}".to_owned())),
            ListStyleType::Square => return Ok(Some("\u{25aa}".to_owned())),
            ListStyleType::Decimal => |_| None,
            ListStyleType::LowerAlpha => alphabetic,
            ListStyleType::UpperAlpha => |number| Some(alphabetic(number)?.to_uppercase()),
            ListStyleType::LowerRoman => roman,
            ListStyleType::UpperRoman => |number| Some(roman(number)?.to_uppercase()),
        };
        let number = self.ordinal(element)?;
        // Numbers that a system cannot express are shown as decimals.
        let text = format(number).unwrap_or_else(|| number.to_string());
        Ok(Some(format!("{text}.")))
    }

    /// The number of a list item, from `<ol start>`, `<ol reversed>`, and
    /// `<li value>`.
    fn ordinal(&mut self, element: NodeId) -> Result<i32, LayoutError> {
        if let Some(ordinal) = self.ordinals.get(&element) {
            return Ok(*ordinal);
        }
        let Some(list) = self.document.node(element)?.parent() else {
            return Ok(1);
        };
        let items: Vec<NodeId> = self
            .document
            .node(list)?
            .children()
            .iter()
            .copied()
            .filter(|&child| {
                self.styles
                    .get(child)
                    .is_some_and(|style| style.display == Display::ListItem)
            })
            .collect();
        let integer = |node: NodeId, name: &str| {
            let value = self.document.attribute(node, name).ok().flatten()?;
            value.trim().parse::<i32>().ok()
        };
        let is_ordered = self.document.tag_name(list).is_ok_and(|name| name == "ol");
        let reversed = is_ordered
            && self
                .document
                .attribute(list, "reversed")
                .ok()
                .flatten()
                .is_some();
        let step = if reversed { -1 } else { 1 };
        let default = if reversed {
            i32::try_from(items.len()).unwrap_or(i32::MAX)
        } else {
            1
        };
        let start = is_ordered.then(|| integer(list, "start")).flatten();
        let mut next = start.unwrap_or(default);
        let mut ordinals = Vec::with_capacity(items.len());
        for item in items {
            let number = integer(item, "value").unwrap_or(next);
            ordinals.push((item, number));
            next = number.saturating_add(step);
        }
        self.ordinals.extend(ordinals);
        Ok(self.ordinals.get(&element).copied().unwrap_or(1))
    }
}

/// a, b, …, z, aa, ab, …
fn alphabetic(number: i32) -> Option<String> {
    let mut rest = u32::try_from(number).ok().filter(|&number| number > 0)?;
    let mut letters = Vec::new();
    while rest > 0 {
        rest -= 1;
        letters.push(char::from(b'a' + (rest % 26) as u8));
        rest /= 26;
    }
    Some(letters.into_iter().rev().collect())
}

fn roman(number: i32) -> Option<String> {
    const DIGITS: [(i32, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    if !(1..4000).contains(&number) {
        return None;
    }
    let mut rest = number;
    let mut text = String::new();
    for (value, digits) in DIGITS {
        while rest >= value {
            text.push_str(digits);
            rest -= value;
        }
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::{alphabetic, roman};

    #[test]
    fn formats_letters_and_roman_numerals() {
        for (number, letters) in [(1, "a"), (26, "z"), (27, "aa"), (52, "az"), (703, "aaa")] {
            assert_eq!(alphabetic(number).as_deref(), Some(letters));
        }
        for (number, digits) in [
            (4, "iv"),
            (14, "xiv"),
            (1994, "mcmxciv"),
            (3999, "mmmcmxcix"),
        ] {
            assert_eq!(roman(number).as_deref(), Some(digits));
        }
        for number in [0, -1, i32::MIN] {
            assert_eq!((alphabetic(number), roman(number)), (None, None));
        }
        assert_eq!(roman(4000), None);
    }
}
