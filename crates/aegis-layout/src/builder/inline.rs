//! Lines of text, atomic inline boxes, and boxes of inline elements.

use aegis_core::{Point, Rect};
use aegis_style::{ComputedStyle, Size, TextAlign, UnicodeBidi};
use unicode_bidi::{BidiInfo, Level};

use super::bidi::BidiText;
use super::breaks::{BreakState, OBJECT};
use super::controls::LinePlace;
use super::floats::FloatingBox;
use super::white_space::{Piece, expand_item_tabs, pieces};
use super::{
    Builder, ContainingBlock, EPSILON, FlowItem, ResolvedEdges, Source, finite_nonneg,
    is_inline_display, resolve_edges,
};
use crate::error::LayoutError;
use crate::text::TextMetrics;
use crate::tree::{BoxKind, LayoutBoxId};

/// An inline element.
#[derive(Clone, Copy)]
struct InlineElement {
    source: Source,
    edges: ResolvedEdges,
    /// Whether it starts on the right.
    rtl: bool,
    /// Set if the text inside is ordered on its own: the level of the element
    /// as a whole.
    isolated: Option<Level>,
}

impl InlineElement {
    fn start_width(&self) -> f32 {
        if self.rtl {
            self.edges.right_outer()
        } else {
            self.edges.left_outer()
        }
    }

    fn end_width(&self) -> f32 {
        if self.rtl {
            self.edges.left_outer()
        } else {
            self.edges.right_outer()
        }
    }
}

/// Collapsed white space between two items.
#[derive(Clone, Copy)]
struct Space {
    width: f32,
    level: Level,
}

/// The start of an inline element that waits for its first content, so that it
/// wraps together with it.
struct Opening {
    inline: InlineElement,
    /// The space in front of the element.
    space: Option<Space>,
}

/// Something on a line, in the order of the document.
enum InlineFrag {
    Text {
        source: Source,
        text: String,
        level: Level,
        width: f32,
        height: f32,
        ascent: f32,
    },
    Atomic {
        box_id: LayoutBoxId,
        level: Level,
        width: f32,
        place: LinePlace,
    },
    Space(Space),
    /// An element that was left out, by its index.
    LeftOut {
        index: usize,
        /// From the place on the line to the place in the content of the parent.
        distance: Point,
    },
    Open {
        inline: InlineElement,
        /// False if the element continues from the line above.
        first: bool,
    },
    Close,
}

#[derive(Default)]
struct InlineLine {
    y: f32,
    used: f32,
    height: f32,
    /// What is above and below the baseline.
    ascent: f32,
    descent: f32,
    frags: Vec<InlineFrag>,
    /// Whether there is text or an atomic box on the line.
    has_items: bool,
    /// Whether the line takes up space without any items.
    force: bool,
}

/// State of laying out consecutive inline content.
struct InlineRun<'a> {
    bidi: &'a BidiText,
    parent: LayoutBoxId,
    content: ContainingBlock,
    parent_style: &'a ComputedStyle,
    /// Left edge of the current line, and the width it has beside floating boxes.
    left: f32,
    available: f32,
    /// Floating boxes that wait for the end of the line.
    floats: Vec<FloatingBox>,
    /// Blocks that were left out and would start below the line, by their index.
    blocks: Vec<usize>,
    base_height: f32,
    base_ascent: f32,
    line: InlineLine,
    /// White space that precedes the next item on the same line.
    space: Option<Space>,
    breaks: BreakState,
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

    /// Width of a line without floating boxes.
    fn full_width(&self) -> f32 {
        self.content.rect.width.max(0.0)
    }

    /// Width of the starts of elements and the white space before the next item.
    fn width_before(&self) -> f32 {
        let opening: f32 = self
            .opening
            .iter()
            .map(|opening| {
                opening.space.map_or(0.0, |space| space.width) + opening.inline.start_width()
            })
            .sum();
        opening + self.space.map_or(0.0, |space| space.width)
    }

    fn add_space(&mut self, space: Space, wraps: bool) {
        if self.line.has_items && !self.collapsed && self.space.is_none() {
            self.space = Some(space);
        }
        self.breaks.add_space(wraps);
    }

    fn start_element(&mut self, inline: InlineElement) {
        let space = self.space.take();
        self.collapsed |= space.is_some();
        self.opening.push(Opening { inline, space });
    }

    fn end_element(&mut self, has_edges: bool) {
        if !has_edges && let Some(opening) = self.opening.pop() {
            // Nothing to show for an empty element.
            if opening.space.is_some() {
                self.space = opening.space;
                self.collapsed = false;
            }
            return;
        }
        self.flush_opening();
        let Some(inline) = self.open.pop() else {
            return;
        };
        self.line.used += inline.end_width();
        self.line.frags.push(InlineFrag::Close);
        self.line.force |= has_edges;
    }

    /// Put the waiting starts of elements on the line.
    fn flush_opening(&mut self) {
        for Opening { inline, space } in std::mem::take(&mut self.opening) {
            self.line.push_space(space);
            self.line.frags.push(InlineFrag::Open {
                inline,
                first: true,
            });
            self.line.used += inline.start_width();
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
        self.end_widths().take(count).sum()
    }

    /// Width at the end of every element that has started, innermost first.
    fn end_widths(&self) -> impl Iterator<Item = f32> {
        let opening = self.opening.iter().map(|opening| &opening.inline);
        self.open
            .iter()
            .chain(opening)
            .rev()
            .map(InlineElement::end_width)
    }
}

impl InlineLine {
    fn push_space(&mut self, space: Option<Space>) {
        if let Some(space) = space {
            self.used += space.width;
            self.frags.push(InlineFrag::Space(space));
        }
    }
}

/// Text that stays on one line if it fits.
struct InlineWord<'a> {
    text: &'a str,
    /// The flow item that the text belongs to, and its place there.
    item: usize,
    start: usize,
    /// Whether it directly continues the previous word.
    joined: bool,
    /// Whether its lines wrap.
    wraps: bool,
    /// Width of white space behind it where the line cannot end.
    trailing: f32,
}

/// The content of a line being finished, as a tree.
struct LineContent {
    elements: Vec<LineElement>,
    /// In the order of the document.
    leaves: Vec<LineLeaf>,
}

/// An inline element on a line.
struct LineElement {
    inline: InlineElement,
    parent: Option<usize>,
    /// Whether the element starts and ends on this line.
    first: bool,
    last: bool,
    /// The leftmost and the rightmost of its leaves on the screen.
    first_position: usize,
    last_position: usize,
}

struct LineLeaf {
    content: LeafContent,
    level: Level,
    width: f32,
    /// Index of the innermost element around it.
    parent: Option<usize>,
}

enum LeafContent {
    Text {
        source: Source,
        text: String,
        height: f32,
        ascent: f32,
    },
    /// A box that was laid out at zero.
    Atomic(LayoutBoxId, LinePlace),
    /// The index of an element that was left out, and [`InlineFrag::LeftOut::distance`].
    LeftOut(usize, Point),
    /// White space, or the place of an element without content.
    Blank,
}

/// A part of an inline element without a gap, which is being filled. Text of
/// both directions can divide an element into several parts on the same line.
struct InlinePart {
    box_id: LayoutBoxId,
    element: usize,
    rel_x: f32,
    left_edge: bool,
}

impl LineElement {
    // The start and the end of the element have edges, but not the places where
    // it wraps.
    fn has_left_edge(&self) -> bool {
        if self.inline.rtl {
            self.last
        } else {
            self.first
        }
    }

    fn has_right_edge(&self) -> bool {
        if self.inline.rtl {
            self.first
        } else {
            self.last
        }
    }
}

impl LineContent {
    fn new(frags: Vec<InlineFrag>, rtl: bool) -> Self {
        let mut content = Self {
            elements: Vec::new(),
            leaves: Vec::with_capacity(frags.len()),
        };
        // Open elements, with the number of leaves in front of each.
        let mut open: Vec<(usize, usize)> = Vec::new();
        for frag in frags {
            let parent = open.last().map(|&(element, _)| element);
            let (leaf, level, width) = match frag {
                InlineFrag::Text {
                    source,
                    text,
                    level,
                    width,
                    height,
                    ascent,
                } => {
                    let text = LeafContent::Text {
                        source,
                        text,
                        height,
                        ascent,
                    };
                    (text, level, width)
                }
                InlineFrag::Atomic {
                    box_id,
                    level,
                    width,
                    place,
                } => (LeafContent::Atomic(box_id, place), level, width),
                InlineFrag::Space(Space { width, level }) => (LeafContent::Blank, level, width),
                InlineFrag::LeftOut { index, distance } => {
                    let level = content.next_level(rtl);
                    (LeafContent::LeftOut(index, distance), level, 0.0)
                }
                InlineFrag::Open { inline, first } => {
                    content.separate(&inline, parent);
                    open.push((content.elements.len(), content.leaves.len()));
                    content.elements.push(LineElement {
                        inline,
                        parent,
                        first,
                        last: false,
                        first_position: usize::MAX,
                        last_position: 0,
                    });
                    continue;
                }
                InlineFrag::Close => {
                    if let Some((element, leaves_before)) = open.pop() {
                        content.elements[element].last = true;
                        content.fill_element(element, leaves_before, rtl);
                        let LineElement { inline, parent, .. } = &content.elements[element];
                        let (inline, parent) = (*inline, *parent);
                        content.separate(&inline, parent);
                    }
                    continue;
                }
            };
            content.leaves.push(LineLeaf {
                content: leaf,
                level,
                width,
                parent,
            });
        }
        while let Some((element, leaves_before)) = open.pop() {
            content.fill_element(element, leaves_before, rtl);
        }
        content
    }

    /// Keep text next to an isolated element from being ordered together with
    /// the text inside.
    fn separate(&mut self, inline: &InlineElement, parent: Option<usize>) {
        if let Some(level) = inline.isolated {
            self.leaves.push(LineLeaf {
                content: LeafContent::Blank,
                level,
                width: 0.0,
                parent,
            });
        }
    }

    /// Give an element without content a place on the line.
    fn fill_element(&mut self, element: usize, leaves_before: usize, rtl: bool) {
        if self.leaves.len() > leaves_before {
            return;
        }
        self.leaves.push(LineLeaf {
            content: LeafContent::Blank,
            level: self.next_level(rtl),
            width: 0.0,
            parent: Some(element),
        });
    }

    /// The level of a leaf without text, which stays next to the one before it.
    fn next_level(&self, rtl: bool) -> Level {
        let base = if rtl { Level::rtl() } else { Level::ltr() };
        self.leaves.last().map_or(base, |leaf| leaf.level)
    }
}

/// The share of the free space on a line that is left of its content.
pub(super) fn line_alignment(style: &ComputedStyle, rtl: bool) -> f32 {
    match style.text_align {
        TextAlign::Center | TextAlign::LegacyCenter => 0.5,
        TextAlign::Right | TextAlign::LegacyRight => 1.0,
        TextAlign::Left | TextAlign::LegacyLeft => 0.0,
        TextAlign::Start | TextAlign::Justify => f32::from(u8::from(rtl)),
        TextAlign::End => f32::from(u8::from(!rtl)),
    }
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
        let items = expand_item_tabs(items);
        let items: &[FlowItem] = &items;
        let bidi = self.bidi_text(items, parent_style)?;
        let mut run = InlineRun {
            bidi: &bidi,
            parent,
            content,
            parent_style,
            left: content.rect.x,
            available: content.rect.width.max(0.0),
            floats: Vec::new(),
            blocks: Vec::new(),
            base_height: base_metrics
                .line_height
                .max(parent_style.font_size.max(0.0)),
            base_ascent: base_metrics
                .ascent
                .max(parent_style.font_size.max(0.0) * 0.8),
            line: InlineLine::default(),
            space: None,
            breaks: BreakState::default(),
            collapsed: false,
            opening: Vec::new(),
            open: Vec::new(),
        };
        run.line = run.new_line(start_y);
        self.fit_line(&mut run);

        for (index, item) in items.iter().enumerate() {
            let next = &items[index + 1..];
            match item {
                FlowItem::Text {
                    source,
                    text,
                    white_space,
                } => {
                    let style = self.style_of(*source)?;
                    let space_width = self.measure(" ", &style).width;
                    let wraps = white_space.wraps();
                    let pieces = pieces(bidi.text(index, text), *white_space);
                    let mut joined = false;
                    for (position, &(start, piece)) in pieces.iter().enumerate() {
                        // Content behind a place where the line can end does not count.
                        let (trailing, next) = match pieces[position + 1..] {
                            [] => (0.0, next),
                            [(_, Piece::Space)] if !wraps => (space_width, next),
                            _ => (0.0, &[][..]),
                        };
                        let (text, is_space) = match piece {
                            Piece::Space => {
                                let space = Space {
                                    width: space_width,
                                    level: bidi.level(index, start),
                                };
                                run.add_space(space, wraps);
                                joined = false;
                                continue;
                            }
                            Piece::KeptSpace(text) => (text, true),
                            Piece::Word(text) => (text, false),
                        };
                        let word = InlineWord {
                            text,
                            item: index,
                            start,
                            joined,
                            wraps,
                            trailing,
                        };
                        joined = true;
                        if is_space {
                            // It sticks out at the end of a line that is full.
                            self.make_room(&mut run, None)?;
                            let metrics = self.measure(text, &style);
                            self.push_text(&mut run, *source, &style, &word, metrics);
                            run.breaks.add_space(true);
                        } else {
                            self.push_inline_word(&mut run, *source, &style, &word, next)?;
                        }
                    }
                }
                FlowItem::WordBreak => run.breaks.add_space(true),
                FlowItem::Break => {
                    run.space = None;
                    run.flush_opening();
                    run.line.force = true;
                    self.finish_inline_line(&mut run)?;
                }
                FlowItem::Clear(clear) => {
                    if let Some(bottom) = self.floats.bottom(*clear, parent_style) {
                        run.line.y = run.line.y.max(bottom);
                        self.fit_line(&mut run);
                    }
                }
                FlowItem::Float { source } => {
                    let float = self.layout_float(*source, content, parent_style, depth + 1)?;
                    let used = run.line.used + run.width_before() + float.width;
                    let fits = !run.line.has_items || used <= run.available + EPSILON;
                    if run.floats.is_empty() && fits {
                        self.place_float(parent, content, parent_style, run.line.y, float)?;
                        self.fit_line(&mut run);
                    } else {
                        run.floats.push(float);
                    }
                }
                FlowItem::OutOfFlow { source } => {
                    let y = run.line.y;
                    let left_out = self.leave_out(parent, *source, content, parent_style, y)?;
                    if is_inline_display(self.style_of(*source)?.display) {
                        let before = run.width_before();
                        let before = if bidi.rtl { -before } else { before };
                        run.line.frags.push(InlineFrag::LeftOut {
                            index: left_out,
                            distance: Point {
                                x: before - content.rect.x,
                                y: -content.rect.y,
                            },
                        });
                    } else if run.line.has_items || run.line.force {
                        run.blocks.push(left_out);
                    }
                }
                FlowItem::InlineStart { source, .. } => {
                    let style = self.style_of(*source)?;
                    let edges = resolve_edges(&style, run.full_width());
                    run.start_element(InlineElement {
                        source: *source,
                        edges,
                        rtl: style.direction.is_rtl(),
                        isolated: matches!(
                            style.unicode_bidi,
                            UnicodeBidi::Isolate
                                | UnicodeBidi::IsolateOverride
                                | UnicodeBidi::Plaintext
                        )
                        .then(|| bidi.level(index, 0)),
                    });
                }
                FlowItem::InlineEnd { has_edges } => run.end_element(*has_edges),
                FlowItem::Atomic { source } | FlowItem::Element { source } => {
                    let level = bidi.level(index, 0);
                    self.push_atomic(&mut run, *source, level, next, depth)?;
                }
            }
        }
        self.finish_inline_line(&mut run)?;
        Ok(run.line.y)
    }

    fn push_atomic(
        &mut self,
        run: &mut InlineRun<'_>,
        source: Source,
        level: Level,
        next: &[FlowItem],
        depth: usize,
    ) -> Result<(), LayoutError> {
        let style = self.style_of(source)?;
        let forced_width =
            if style.width == Size::Auto && !self.is_replaced_source(&style, source)? {
                let available = run.full_width();
                let width = self.intrinsic_width_source(source, available, depth + 1)?;
                Some(width.min(available))
            } else {
                None
            };
        let child = self.layout_subject(
            source,
            run.content,
            Point::default(),
            forced_width,
            None,
            depth + 1,
        )?;
        let child_box = self.box_ref(child)?;
        let outer_width = child_box.outer_width();
        let outer_height = child_box.outer_height();
        let (place, descent) = self.line_place(child, &style, run.parent_style)?;

        let wraps = match self.document.node(source.node())?.parent() {
            Some(parent) => self
                .styles
                .get(parent)
                .is_none_or(|style| style.white_space.wraps()),
            None => true,
        };
        let needed = self.needed_width(run, outer_width, (OBJECT, OBJECT), wraps, 0.0, next)?;
        self.make_room(run, needed)?;
        run.breaks.add_text(OBJECT, wraps);
        let line = &mut run.line;
        line.frags.push(InlineFrag::Atomic {
            box_id: child,
            level,
            width: outer_width,
            place,
        });
        line.used += outer_width;
        line.height = line.height.max(outer_height);
        if let LinePlace::Baseline(ascent) = place {
            line.ascent = line.ascent.max(ascent);
            line.descent = line.descent.max(descent);
        }
        line.has_items = true;
        Ok(())
    }

    /// The width that has to be left on the line for an item, or `None` if the
    /// line cannot end in front of it. `ends` are its first and last character,
    /// `trailing` is the width of the white space that stays with it.
    fn needed_width(
        &self,
        run: &InlineRun<'_>,
        width: f32,
        ends: (char, char),
        wraps: bool,
        trailing: f32,
        next: &[FlowItem],
    ) -> Result<Option<f32>, LayoutError> {
        if run.breaks.allows(ends.0, wraps) {
            let attached = self.attached_width(run, ends.1, wraps, trailing, next)?;
            return Ok(Some(width + attached));
        }
        // What belongs together is only divided if a whole line is too short.
        Ok(wraps.then(|| width + run.closing_width(next)))
    }

    /// Width of the content that stays on the same line as the item before it:
    /// the edges of elements that end, and text without a space in between.
    fn attached_width(
        &self,
        run: &InlineRun<'_>,
        last: char,
        wraps: bool,
        trailing: f32,
        next: &[FlowItem],
    ) -> Result<f32, LayoutError> {
        let mut breaks = BreakState::default();
        breaks.add_text(last, wraps);
        if trailing > 0.0 {
            breaks.add_space(false);
        }
        let mut width = trailing;
        let mut ended = 0;
        let mut started: Vec<f32> = Vec::new();
        for item in next {
            match item {
                FlowItem::InlineStart { source, .. } => {
                    let style = self.style_of(*source)?;
                    let inline = InlineElement {
                        source: *source,
                        edges: resolve_edges(&style, run.full_width()),
                        rtl: style.direction.is_rtl(),
                        isolated: None,
                    };
                    width += inline.start_width();
                    started.push(inline.end_width());
                }
                FlowItem::InlineEnd { .. } => {
                    width += started.pop().unwrap_or_else(|| {
                        ended += 1;
                        run.end_widths().nth(ended - 1).unwrap_or_default()
                    });
                }
                FlowItem::Text {
                    source,
                    text,
                    white_space,
                } => {
                    let style = self.style_of(*source)?;
                    let wraps = white_space.wraps();
                    for (_, piece) in pieces(text, *white_space) {
                        let text = match piece {
                            Piece::KeptSpace(_) => return Ok(width),
                            Piece::Space if wraps => return Ok(width),
                            Piece::Space => {
                                breaks.add_space(false);
                                width += self.measure(" ", &style).width;
                                continue;
                            }
                            Piece::Word(text) => text,
                        };
                        let (first, last) = ends(text);
                        if breaks.allows(first, wraps) {
                            return Ok(width);
                        }
                        width += self.measure(text, &style).width;
                        breaks.add_text(last, wraps);
                    }
                }
                FlowItem::Float { .. } | FlowItem::OutOfFlow { .. } => {}
                FlowItem::Atomic { .. }
                | FlowItem::Element { .. }
                | FlowItem::Break
                | FlowItem::Clear(_)
                | FlowItem::WordBreak => break,
            }
        }
        Ok(width)
    }

    /// Start a new line if less than `needed` is left on the current one, and add
    /// what comes before the next item: starting elements and white space.
    fn make_room(
        &mut self,
        run: &mut InlineRun<'_>,
        needed: Option<f32>,
    ) -> Result<(), LayoutError> {
        if let Some(needed) = needed {
            let used = run.line.used + run.width_before() + needed;
            if run.line.has_items && used > run.available + EPSILON {
                self.finish_inline_line(run)?;
            }
            // There can be more space below a floating box.
            while !run.line.has_items
                && run.available < run.full_width()
                && run.line.used + run.width_before() + needed > run.available + EPSILON
                && let Some(y) = self.floats.next_bottom(run.line.y)
            {
                run.line.y = y;
                self.fit_line(run);
            }
        }
        run.flush_opening();
        let space = run.space.take();
        run.line.push_space(space);
        run.collapsed = false;
        Ok(())
    }

    fn push_inline_word(
        &mut self,
        run: &mut InlineRun<'_>,
        source: Source,
        style: &ComputedStyle,
        word: &InlineWord<'_>,
        next: &[FlowItem],
    ) -> Result<(), LayoutError> {
        let metrics = self.measure(word.text, style);
        let ends = ends(word.text);
        let needed =
            self.needed_width(run, metrics.width, ends, word.wraps, word.trailing, next)?;
        self.make_room(run, needed)?;
        if word.wraps && metrics.width > run.available + EPSILON {
            self.push_split_word(run, source, style, word)?;
        } else {
            self.push_text(run, source, style, word, metrics);
        }
        run.breaks.add_text(ends.1, word.wraps);
        Ok(())
    }

    /// Put text on the line, with one box for each direction in it.
    fn push_text(
        &self,
        run: &mut InlineRun<'_>,
        source: Source,
        style: &ComputedStyle,
        word: &InlineWord<'_>,
        metrics: TextMetrics,
    ) {
        let runs = run
            .bidi
            .runs(word.item, word.start..word.start + word.text.len());
        let is_whole = runs.len() == 1;
        let mut joined = word.joined;
        for (range, level) in runs {
            let part = &word.text[range.start - word.start..range.end - word.start];
            let mut metrics = metrics;
            if !is_whole {
                metrics.width = self.measure(part, style).width;
            }
            // One box for many characters rather than one for each.
            if std::mem::take(&mut joined)
                && let Some(InlineFrag::Text {
                    text,
                    width,
                    level: last_level,
                    ..
                }) = run.line.frags.last_mut()
                && *last_level == level
            {
                text.push_str(part);
                *width += metrics.width;
                run.line.used += metrics.width;
                continue;
            }
            push_text_frag(
                &mut run.line,
                source,
                part.to_owned(),
                level,
                metrics,
                style,
            );
        }
    }

    /// Break a word that is wider than a whole line.
    fn push_split_word(
        &mut self,
        run: &mut InlineRun<'_>,
        source: Source,
        style: &ComputedStyle,
        word: &InlineWord<'_>,
    ) -> Result<(), LayoutError> {
        let mut start = 0;
        while start < word.text.len() {
            let limit = (run.available - run.line.used).max(0.0);
            let mut end = start;
            // Joined letters are narrower than separate ones, so the text fits.
            let mut width = 0.0;
            for ch in word.text[start..].chars() {
                width += self.measure(ch.encode_utf8(&mut [0; 4]), style).width;
                if end > start && width > limit + EPSILON {
                    break;
                }
                end += ch.len_utf8();
            }
            let text = &word.text[start..end];
            let chunk = InlineWord {
                text,
                item: word.item,
                start: word.start + start,
                joined: false,
                wraps: true,
                trailing: 0.0,
            };
            self.push_text(run, source, style, &chunk, self.measure(text, style));
            start = end;
            if start < word.text.len() {
                self.finish_inline_line(run)?;
            }
        }
        Ok(())
    }

    /// Set the edges of the current line, which starts and ends next to floating
    /// boxes.
    fn fit_line(&self, run: &mut InlineRun<'_>) {
        let rect = run.content.rect;
        let (left, right) = self
            .floats
            .bounds(run.line.y, run.base_height, rect.x, rect.right());
        run.left = left;
        run.available = if left > rect.x || right < rect.right() {
            (right - left).max(0.0)
        } else {
            run.full_width()
        };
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
        run.breaks = BreakState::default();
        run.collapsed = false;
        for opening in &mut run.opening {
            opening.space = None;
        }

        let rtl = run.bidi.rtl;
        let to_right = line_alignment(run.parent_style, rtl);
        // Content that is too wide sticks out at the end of the line.
        let left_over = run.available - line.used;
        let offset = if left_over >= 0.0 {
            left_over * to_right
        } else if rtl {
            left_over
        } else {
            0.0
        };
        let left = run.left + offset;
        let line_id = self.alloc_box(BoxKind::Line, None)?;
        let ascent = line.ascent.max(run.base_ascent);
        let line_height = line.height.max(run.base_height);
        let line_height = line_height.max(ascent + line.descent).max(0.0);
        let baseline = line.y + ascent;
        let rect = Rect::new(run.left, line.y, finite_nonneg(run.available), line_height);
        self.place_line_content(line_id, line.frags, rtl, left, baseline, rect)?;

        let line_box = self.box_mut(line_id)?;
        line_box.rect = rect;
        line_box.content_rect = rect;
        line_box.scroll_width = rect.width;
        line_box.scroll_height = rect.height;
        self.box_mut(run.parent)?.children.push(line_id);

        run.line.y = line.y + line_height;
        for index in run.blocks.drain(..) {
            self.set_static_point(index, None, run.line.y - run.content.rect.y);
        }
        for float in std::mem::take(&mut run.floats) {
            self.place_float(run.parent, run.content, run.parent_style, run.line.y, float)?;
        }
        self.fit_line(run);
        for &inline in &run.open {
            run.line.frags.push(InlineFrag::Open {
                inline,
                first: false,
            });
        }
        Ok(())
    }

    /// Place the content of a line from left to right, starting at `left`. The
    /// boxes of a line have the order in which they appear on screen.
    fn place_line_content(
        &mut self,
        line_id: LayoutBoxId,
        frags: Vec<InlineFrag>,
        rtl: bool,
        left: f32,
        baseline: f32,
        line: Rect,
    ) -> Result<(), LayoutError> {
        let LineContent {
            mut elements,
            mut leaves,
        } = LineContent::new(frags, rtl);
        let levels: Vec<Level> = leaves.iter().map(|leaf| leaf.level).collect();
        let order: Vec<usize> = if levels.iter().all(|level| level.number() == 0) {
            (0..leaves.len()).collect()
        } else {
            BidiInfo::reorder_visual(&levels)
        };
        for (position, &index) in order.iter().enumerate() {
            let mut parent = leaves[index].parent;
            while let Some(element) = parent {
                let element = &mut elements[element];
                element.first_position = element.first_position.min(position);
                element.last_position = position;
                parent = element.parent;
            }
        }

        let mut x = 0.0;
        let mut parts: Vec<InlinePart> = Vec::new();
        for (position, &index) in order.iter().enumerate() {
            let leaf = &mut leaves[index];
            let content = std::mem::replace(&mut leaf.content, LeafContent::Blank);
            let width = leaf.width;
            // Elements around the leaf, outermost first.
            let mut path = Vec::new();
            let mut parent = leaf.parent;
            while let Some(element) = parent {
                path.push(element);
                parent = elements[element].parent;
            }
            path.reverse();
            let shared = parts
                .iter()
                .zip(&path)
                .take_while(|(part, element)| part.element == **element)
                .count();
            while parts.len() > shared
                && let Some(part) = parts.pop()
            {
                let element = &elements[part.element];
                self.end_inline_part(&part, element, position, left, &mut x, baseline)?;
            }
            for &index in &path[shared..] {
                let element = &elements[index];
                let box_id = self.alloc_box(BoxKind::Inline, Some(element.inline.source.node()))?;
                self.box_mut(box_id)?.pseudo = element.inline.source.pseudo();
                let parent = parts.last().map_or(line_id, |part| part.box_id);
                self.box_mut(parent)?.children.push(box_id);
                let left_edge = element.first_position == position && element.has_left_edge();
                parts.push(InlinePart {
                    box_id,
                    element: index,
                    rel_x: x,
                    left_edge,
                });
                if left_edge {
                    x += element.inline.edges.left_outer();
                }
            }

            let child = match content {
                LeafContent::Text {
                    source,
                    text,
                    height,
                    ascent,
                } => {
                    let rect = Rect::new(
                        left + x,
                        baseline - ascent,
                        finite_nonneg(width),
                        finite_nonneg(height),
                    );
                    let id = self.text_box(source, text, rect, baseline)?;
                    self.box_mut(id)?.rtl = levels[index].is_rtl();
                    Some(id)
                }
                LeafContent::Atomic(box_id, place) => {
                    let top = match place {
                        LinePlace::Baseline(ascent) => baseline - ascent,
                        LinePlace::Top => line.y,
                        LinePlace::Bottom(height) => line.bottom() - height,
                    };
                    self.translate_box(box_id, left + x, top)?;
                    Some(box_id)
                }
                LeafContent::LeftOut(index, distance) => {
                    let place = left + x + distance.x;
                    self.set_static_point(index, Some(place), line.y + distance.y);
                    None
                }
                LeafContent::Blank => None,
            };
            if let Some(child) = child {
                let parent = parts.last().map_or(line_id, |part| part.box_id);
                self.box_mut(parent)?.children.push(child);
            }
            x += width;
        }
        while let Some(part) = parts.pop() {
            let element = &elements[part.element];
            self.end_inline_part(&part, element, order.len(), left, &mut x, baseline)?;
        }
        Ok(())
    }

    fn text_box(
        &mut self,
        source: Source,
        text: String,
        rect: Rect,
        baseline: f32,
    ) -> Result<LayoutBoxId, LayoutError> {
        if self.text_fragments >= self.limits.max_text_fragments {
            return Err(LayoutError::LimitExceeded("text fragment count"));
        }
        self.text_fragments += 1;
        let id = self.alloc_box(BoxKind::Text, Some(source.node()))?;
        let text_box = self.box_mut(id)?;
        text_box.pseudo = source.pseudo();
        text_box.rect = rect;
        text_box.content_rect = rect;
        text_box.text = Some(text);
        text_box.baseline = baseline;
        text_box.scroll_width = rect.width;
        text_box.scroll_height = rect.height;
        Ok(id)
    }

    /// Set the geometry of one part of an inline element that ends at `x`, in
    /// front of the leaf at `position`. The height follows from the font alone
    /// and does not affect the line.
    fn end_inline_part(
        &mut self,
        part: &InlinePart,
        element: &LineElement,
        position: usize,
        left: f32,
        x: &mut f32,
        baseline: f32,
    ) -> Result<(), LayoutError> {
        let style = self.style_of(element.inline.source)?;
        let metrics = self.measure("", &style);
        let mut edges = element.inline.edges;
        let right_edge = element.last_position < position && element.has_right_edge();
        if right_edge {
            *x += edges.right_outer();
        }
        let right = *x;
        for sides in [&mut edges.margin, &mut edges.border, &mut edges.padding] {
            if !part.left_edge {
                sides.left = 0.0;
            }
            if !right_edge {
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
    source: Source,
    text: String,
    level: Level,
    metrics: TextMetrics,
    style: &ComputedStyle,
) {
    let height = metrics
        .line_height
        .max(metrics.ascent + metrics.descent)
        .max(style.font_size.max(0.0));
    line.frags.push(InlineFrag::Text {
        source,
        text,
        level,
        width: metrics.width,
        height,
        ascent: metrics.ascent,
    });
    line.used += metrics.width;
    line.height = line.height.max(height);
    line.ascent = line.ascent.max(metrics.ascent);
    line.descent = line.descent.max(height - metrics.ascent);
    line.has_items = true;
}

/// The first and the last character of a text.
pub(super) fn ends(text: &str) -> (char, char) {
    let mut chars = text.chars();
    let first = chars.next().unwrap_or(OBJECT);
    (first, chars.next_back().unwrap_or(first))
}
