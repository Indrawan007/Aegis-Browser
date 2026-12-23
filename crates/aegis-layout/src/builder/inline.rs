//! Lines of text, atomic inline boxes, and boxes of inline elements.

use aegis_core::{Point, Rect};
use aegis_dom::NodeId;
use aegis_style::{ComputedStyle, Size, TextAlign};

use super::breaks::segments;
use super::{
    Builder, ContainingBlock, EPSILON, FlowItem, ResolvedEdges, finite_nonneg, is_css_space,
};
use crate::error::LayoutError;
use crate::text::TextMetrics;
use crate::tree::{BoxKind, LayoutBoxId};

/// An inline element with a box of its own.
#[derive(Clone, Copy)]
struct InlineElement {
    element: NodeId,
    edges: ResolvedEdges,
}

/// The start of an inline element that waits for its first content, so that it
/// wraps together with it.
struct Opening {
    inline: InlineElement,
    /// Width of the collapsed space in front of the element.
    space: f32,
}

enum InlineFrag {
    Text {
        owner: NodeId,
        text: String,
        rel_x: f32,
        width: f32,
        height: f32,
        ascent: f32,
    },
    Atomic {
        box_id: LayoutBoxId,
    },
    Open {
        inline: InlineElement,
        /// False if the element continues from the line above.
        first: bool,
        rel_x: f32,
    },
    Close {
        rel_x: f32,
    },
}

#[derive(Default)]
struct InlineLine {
    y: f32,
    used: f32,
    height: f32,
    ascent: f32,
    frags: Vec<InlineFrag>,
    /// Whether there is text or an atomic box on the line.
    has_items: bool,
    /// Whether the line takes up space without any items.
    force: bool,
}

/// State of laying out consecutive inline content.
struct InlineRun<'a> {
    parent: LayoutBoxId,
    content: ContainingBlock,
    parent_style: &'a ComputedStyle,
    available: f32,
    base_height: f32,
    base_ascent: f32,
    line: InlineLine,
    /// Width of white space that precedes the next item on the same line.
    space: Option<f32>,
    /// Whether `opening` holds the space before the next item, so that further
    /// white space collapses.
    collapsed: bool,
    opening: Vec<Opening>,
    /// Elements that started before the current position, outermost first.
    open: Vec<InlineElement>,
}

impl InlineRun<'_> {
    fn new_line(&self, y: f32) -> InlineLine {
        InlineLine {
            y,
            height: self.base_height,
            ascent: self.base_ascent,
            ..InlineLine::default()
        }
    }

    fn add_space(&mut self, width: f32) {
        if self.line.has_items && !self.collapsed && self.space.is_none() {
            self.space = Some(width);
        }
    }

    fn start_element(&mut self, inline: InlineElement) {
        let space = self.space.take();
        self.collapsed |= space.is_some();
        self.opening.push(Opening {
            inline,
            space: space.unwrap_or_default(),
        });
    }

    fn end_element(&mut self, has_edges: bool) {
        if !has_edges && let Some(opening) = self.opening.pop() {
            // Nothing to show for an empty element.
            if opening.space > 0.0 {
                self.space = Some(opening.space);
                self.collapsed = false;
            }
            return;
        }
        self.flush_opening();
        let Some(inline) = self.open.pop() else {
            return;
        };
        self.line.used += inline.edges.right_outer();
        self.line.frags.push(InlineFrag::Close {
            rel_x: self.line.used,
        });
        self.line.force |= has_edges;
    }

    /// Put the waiting starts of elements on the line.
    fn flush_opening(&mut self) {
        for Opening { inline, space } in std::mem::take(&mut self.opening) {
            self.line.used += space;
            self.line.frags.push(InlineFrag::Open {
                inline,
                first: true,
                rel_x: self.line.used,
            });
            self.line.used += inline.edges.left_outer();
            self.open.push(inline);
        }
    }

    /// Width of the edges that directly follow an item because `next` ends
    /// elements.
    fn closing_width(&self, next: &[FlowItem]) -> f32 {
        let count = next
            .iter()
            .take_while(|item| matches!(item, FlowItem::InlineEnd { .. }))
            .count();
        let opening = self.opening.iter().map(|opening| &opening.inline);
        self.open
            .iter()
            .chain(opening)
            .rev()
            .take(count)
            .map(|inline| inline.edges.right_outer())
            .sum()
    }
}

/// Text that stays on one line if it fits.
struct InlineWord<'a> {
    text: &'a str,
    /// Whether it directly continues the previous word.
    joined: bool,
    /// Width of the edges that directly follow it.
    closing: f32,
}

/// The part of an inline element on the line being finished.
struct InlinePart {
    box_id: LayoutBoxId,
    inline: InlineElement,
    first: bool,
    rel_x: f32,
}

impl Builder<'_> {
    pub(super) fn layout_inline_run(
        &mut self,
        parent: LayoutBoxId,
        content: ContainingBlock,
        parent_style: &ComputedStyle,
        start_y: f32,
        items: &[FlowItem],
        depth: usize,
    ) -> Result<f32, LayoutError> {
        if depth > self.limits.max_depth {
            return Err(LayoutError::LimitExceeded("inline layout depth"));
        }
        let base_metrics = self.measure("", parent_style);
        let mut run = InlineRun {
            parent,
            content,
            parent_style,
            available: content.rect.width.max(0.0),
            base_height: base_metrics
                .line_height
                .max(parent_style.font_size.max(0.0)),
            base_ascent: base_metrics
                .ascent
                .max(parent_style.font_size.max(0.0) * 0.8),
            line: InlineLine::default(),
            space: None,
            collapsed: false,
            opening: Vec::new(),
            open: Vec::new(),
        };
        run.line = run.new_line(start_y);

        for (index, item) in items.iter().enumerate() {
            let next = &items[index + 1..];
            match item {
                FlowItem::Text { owner, text } => {
                    let style = self.element_style(*owner)?;
                    let space = self.measure(" ", &style).width;
                    let mut rest = text.as_str();
                    while !rest.is_empty() {
                        let word = rest.trim_start_matches(is_css_space);
                        if word.len() < rest.len() {
                            run.add_space(space);
                        }
                        let end = word.find(is_css_space).unwrap_or(word.len());
                        rest = &word[end..];
                        if end > 0 {
                            let mut parts = segments(&word[..end]).peekable();
                            let mut joined = false;
                            while let Some(part) = parts.next() {
                                let closing = if rest.is_empty() && parts.peek().is_none() {
                                    run.closing_width(next)
                                } else {
                                    0.0
                                };
                                let part = InlineWord {
                                    text: part,
                                    joined,
                                    closing,
                                };
                                self.push_inline_word(&mut run, *owner, &style, &part)?;
                                joined = true;
                            }
                        }
                    }
                }
                FlowItem::Break => {
                    run.space = None;
                    run.flush_opening();
                    run.line.force = true;
                    self.finish_inline_line(&mut run)?;
                }
                FlowItem::InlineStart { element, .. } => {
                    let style = self.element_style(*element)?;
                    let edges = self.resolve_edges(&style, run.available);
                    run.start_element(InlineElement {
                        element: *element,
                        edges,
                    });
                }
                FlowItem::InlineEnd { has_edges } => run.end_element(*has_edges),
                FlowItem::Atomic { element } | FlowItem::Element { element } => {
                    let closing = run.closing_width(next);
                    self.push_atomic(&mut run, *element, closing, depth)?;
                }
            }
        }
        self.finish_inline_line(&mut run)?;
        Ok(run.line.y)
    }

    fn push_atomic(
        &mut self,
        run: &mut InlineRun<'_>,
        element: NodeId,
        closing: f32,
        depth: usize,
    ) -> Result<(), LayoutError> {
        let style = self.element_style(element)?;
        let forced_width = if style.width == Size::Auto && !self.is_replaced(&style, element)? {
            let width = self.intrinsic_width(element, run.available, depth + 1)?;
            Some(width.min(run.available))
        } else {
            None
        };
        let child = self.layout_element(
            element,
            run.content,
            Point::default(),
            forced_width,
            None,
            depth + 1,
        )?;
        let child_box = self.box_ref(child)?;
        let outer_width = child_box.outer_width();
        let outer_height = child_box.outer_height();

        self.make_room(run, outer_width + closing)?;
        let line = &mut run.line;
        self.translate_box(child, run.content.rect.x + line.used, line.y)?;
        line.frags.push(InlineFrag::Atomic { box_id: child });
        line.used += outer_width;
        line.height = line.height.max(outer_height);
        line.ascent = line.ascent.max(outer_height);
        line.has_items = true;
        Ok(())
    }

    /// Start a new line if an item of `width` no longer fits, and add what comes
    /// before the item: starting elements and white space.
    fn make_room(&mut self, run: &mut InlineRun<'_>, width: f32) -> Result<(), LayoutError> {
        let before: f32 = run
            .opening
            .iter()
            .map(|opening| opening.space + opening.inline.edges.left_outer())
            .sum();
        let before = before + run.space.unwrap_or_default();
        if run.line.has_items && run.line.used + before + width > run.available + EPSILON {
            self.finish_inline_line(run)?;
        }
        run.flush_opening();
        run.line.used += run.space.take().unwrap_or_default();
        run.collapsed = false;
        Ok(())
    }

    fn push_inline_word(
        &mut self,
        run: &mut InlineRun<'_>,
        owner: NodeId,
        style: &ComputedStyle,
        word: &InlineWord<'_>,
    ) -> Result<(), LayoutError> {
        let metrics = self.measure(word.text, style);
        self.make_room(run, metrics.width + word.closing)?;
        if metrics.width > run.available + EPSILON {
            return self.push_split_word(run, owner, style, word.text, &metrics);
        }
        // One box for many characters rather than one for each.
        if word.joined
            && let Some(InlineFrag::Text { text, width, .. }) = run.line.frags.last_mut()
        {
            text.push_str(word.text);
            *width += metrics.width;
            run.line.used += metrics.width;
            return Ok(());
        }
        push_text_frag(&mut run.line, owner, word.text.to_owned(), metrics, style);
        Ok(())
    }

    /// Break a word that is wider than a whole line.
    fn push_split_word(
        &mut self,
        run: &mut InlineRun<'_>,
        owner: NodeId,
        style: &ComputedStyle,
        word: &str,
        metrics: &TextMetrics,
    ) -> Result<(), LayoutError> {
        let chars: Vec<char> = word.chars().collect();
        let mut index = 0;
        while index < chars.len() {
            let limit = (run.available - run.line.used).max(0.0);
            let mut chunk = String::new();
            let mut chunk_width = 0.0;
            while index < chars.len() {
                let ch = chars[index];
                let width = self.measure(ch.encode_utf8(&mut [0; 4]), style).width;
                if !chunk.is_empty() && chunk_width + width > limit + EPSILON {
                    break;
                }
                chunk.push(ch);
                chunk_width += width;
                index += 1;
            }
            let mut chunk_metrics = *metrics;
            chunk_metrics.width = chunk_width;
            push_text_frag(&mut run.line, owner, chunk, chunk_metrics, style);
            if index < chars.len() {
                self.finish_inline_line(run)?;
            }
        }
        Ok(())
    }

    /// Create the boxes of the current line and continue below it. Does nothing
    /// for a line without content.
    fn finish_inline_line(&mut self, run: &mut InlineRun<'_>) -> Result<(), LayoutError> {
        if !run.line.has_items && !run.line.force {
            return Ok(());
        }
        let next_line = run.new_line(run.line.y);
        let line = std::mem::replace(&mut run.line, next_line);
        run.space = None;
        run.collapsed = false;
        for opening in &mut run.opening {
            opening.space = 0.0;
        }

        let left_over = (run.available - line.used).max(0.0);
        let offset = match run.parent_style.text_align {
            TextAlign::Center | TextAlign::LegacyCenter => left_over / 2.0,
            TextAlign::Right | TextAlign::End | TextAlign::LegacyRight => left_over,
            TextAlign::Left | TextAlign::LegacyLeft | TextAlign::Start | TextAlign::Justify => 0.0,
        };
        let left = run.content.rect.x + offset;
        let line_id = self.alloc_box(BoxKind::Line, None)?;
        let line_height = line.height.max(run.base_height).max(0.0);
        let baseline = line.y + line.ascent.max(run.base_ascent);
        let mut parts: Vec<InlinePart> = Vec::new();
        for frag in line.frags {
            let child = match frag {
                InlineFrag::Text {
                    owner,
                    text,
                    rel_x,
                    width,
                    height,
                    ascent,
                } => {
                    let rect = Rect::new(
                        left + rel_x,
                        baseline - ascent,
                        finite_nonneg(width),
                        finite_nonneg(height),
                    );
                    self.text_box(owner, text, rect, baseline)?
                }
                InlineFrag::Atomic { box_id } => {
                    self.translate_box(box_id, offset, 0.0)?;
                    box_id
                }
                InlineFrag::Open {
                    inline,
                    first,
                    rel_x,
                } => {
                    let box_id = self.alloc_box(BoxKind::Inline, Some(inline.element))?;
                    let parent = parts.last().map_or(line_id, |part| part.box_id);
                    self.box_mut(parent)?.children.push(box_id);
                    parts.push(InlinePart {
                        box_id,
                        inline,
                        first,
                        rel_x,
                    });
                    continue;
                }
                InlineFrag::Close { rel_x } => {
                    if let Some(part) = parts.pop() {
                        self.place_inline_part(&part, left, rel_x, baseline, true)?;
                    }
                    continue;
                }
            };
            let parent = parts.last().map_or(line_id, |part| part.box_id);
            self.box_mut(parent)?.children.push(child);
        }
        for part in &parts {
            self.place_inline_part(part, left, line.used, baseline, false)?;
        }

        let rect = Rect::new(
            run.content.rect.x,
            line.y,
            finite_nonneg(run.content.rect.width),
            line_height,
        );
        let line_box = self.box_mut(line_id)?;
        line_box.rect = rect;
        line_box.content_rect = rect;
        line_box.scroll_width = rect.width;
        line_box.scroll_height = rect.height;
        self.box_mut(run.parent)?.children.push(line_id);

        run.line.y = line.y + line_height;
        for &inline in &run.open {
            run.line.frags.push(InlineFrag::Open {
                inline,
                first: false,
                rel_x: 0.0,
            });
        }
        Ok(())
    }

    fn text_box(
        &mut self,
        owner: NodeId,
        text: String,
        rect: Rect,
        baseline: f32,
    ) -> Result<LayoutBoxId, LayoutError> {
        if self.text_fragments >= self.limits.max_text_fragments {
            return Err(LayoutError::LimitExceeded("text fragment count"));
        }
        self.text_fragments += 1;
        let id = self.alloc_box(BoxKind::Text, Some(owner))?;
        let text_box = self.box_mut(id)?;
        text_box.rect = rect;
        text_box.content_rect = rect;
        text_box.text = Some(text);
        text_box.baseline = baseline;
        text_box.scroll_width = rect.width;
        text_box.scroll_height = rect.height;
        Ok(id)
    }

    /// Set the geometry of one part of an inline element that ends at `right`.
    /// Left edges belong to the first part and right edges to the last one. The
    /// height follows from the font alone and does not affect the line.
    fn place_inline_part(
        &mut self,
        part: &InlinePart,
        left: f32,
        right: f32,
        baseline: f32,
        last: bool,
    ) -> Result<(), LayoutError> {
        let style = self.element_style(part.inline.element)?;
        let metrics = self.measure("", &style);
        let mut edges = part.inline.edges;
        for sides in [&mut edges.margin, &mut edges.border, &mut edges.padding] {
            if !part.first {
                sides.left = 0.0;
            }
            if !last {
                sides.right = 0.0;
            }
        }
        edges.margin.top = 0.0;
        edges.margin.bottom = 0.0;

        let ResolvedEdges {
            margin,
            border,
            padding,
        } = edges;
        let x = left + part.rel_x + margin.left;
        let rect = Rect::new(
            x,
            baseline - metrics.content_ascent - padding.top - border.top,
            finite_nonneg(left + right - margin.right - x),
            metrics.content_ascent
                + metrics.content_descent
                + padding.vertical()
                + border.vertical(),
        );
        let part_box = self.box_mut(part.box_id)?;
        part_box.rect = rect;
        part_box.content_rect = Rect::new(
            rect.x + border.left + padding.left,
            rect.y + border.top + padding.top,
            finite_nonneg(rect.width - border.horizontal() - padding.horizontal()),
            metrics.content_ascent + metrics.content_descent,
        );
        part_box.margin = margin;
        part_box.border = border;
        part_box.padding = padding;
        Ok(())
    }
}

fn push_text_frag(
    line: &mut InlineLine,
    owner: NodeId,
    text: String,
    metrics: TextMetrics,
    style: &ComputedStyle,
) {
    let height = metrics
        .line_height
        .max(metrics.ascent + metrics.descent)
        .max(style.font_size.max(0.0));
    line.frags.push(InlineFrag::Text {
        owner,
        text,
        rel_x: line.used,
        width: metrics.width,
        height,
        ascent: metrics.ascent,
    });
    line.used += metrics.width;
    line.height = line.height.max(height);
    line.ascent = line.ascent.max(metrics.ascent);
    line.has_items = true;
}
