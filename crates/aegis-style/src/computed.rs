//! Computed style data model for the M2 style engine.

use std::collections::BTreeMap;
use std::sync::Arc;

use aegis_css::{Calc, Color};
use aegis_dom::NodeId;

use crate::layers::{ImageLayers, ImagePosition, LayerKind};
use crate::shadow::BoxShadow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    None,
    Block,
    Inline,
    InlineBlock,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
    FlowRoot,
    ListItem,
    Contents,
    Table,
    InlineTable,
    TableRowGroup,
    TableHeaderGroup,
    TableFooterGroup,
    TableRow,
    TableCell,
    TableColumnGroup,
    TableColumn,
    TableCaption,
}

impl Display {
    /// The display type of the same box as a block of its own.
    #[must_use]
    pub const fn blockified(self) -> Self {
        match self {
            Self::InlineFlex => Self::Flex,
            Self::InlineGrid => Self::Grid,
            Self::InlineTable => Self::Table,
            Self::None
            | Self::Contents
            | Self::Block
            | Self::FlowRoot
            | Self::ListItem
            | Self::Flex
            | Self::Grid
            | Self::Table => self,
            _ => Self::Block,
        }
    }

    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "none" => Self::None,
            "block" => Self::Block,
            "inline" => Self::Inline,
            "inline-block" => Self::InlineBlock,
            "flex" => Self::Flex,
            "inline-flex" => Self::InlineFlex,
            "grid" => Self::Grid,
            "inline-grid" => Self::InlineGrid,
            "flow-root" => Self::FlowRoot,
            "list-item" => Self::ListItem,
            "contents" => Self::Contents,
            "table" => Self::Table,
            "inline-table" => Self::InlineTable,
            "table-row-group" => Self::TableRowGroup,
            "table-header-group" => Self::TableHeaderGroup,
            "table-footer-group" => Self::TableFooterGroup,
            "table-row" => Self::TableRow,
            "table-cell" => Self::TableCell,
            "table-column-group" => Self::TableColumnGroup,
            "table-column" => Self::TableColumn,
            "table-caption" => Self::TableCaption,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    Static,
    Relative,
    Absolute,
    Fixed,
    Sticky,
}

impl Position {
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "static" => Self::Static,
            "relative" => Self::Relative,
            "absolute" => Self::Absolute,
            "fixed" => Self::Fixed,
            "sticky" => Self::Sticky,
            _ => return None,
        })
    }
}

/// One of the two generated boxes of an element, `::before` and `::after`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PseudoKind {
    Before,
    After,
}

impl PseudoKind {
    /// Both kinds, in document order.
    pub const ALL: [Self; 2] = [Self::Before, Self::After];

    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "before" => Self::Before,
            "after" => Self::After,
            _ => return None,
        })
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Before => "before",
            Self::After => "after",
        }
    }
}

/// One part of a `content` value. Consecutive parts follow each other without
/// a separator.
#[derive(Clone, Debug, PartialEq)]
pub enum ContentPart {
    /// A quoted string.
    Text(String),
    /// The attribute of the element, or `fallback` if it has none.
    Attr {
        name: String,
        fallback: String,
    },
    /// An image, from `url(...)`. Only the box is generated; the image itself
    /// is not drawn as content.
    Url(String),
    /// `counter(name)`. Counters are not kept, so this counts as empty text.
    Counter(String),
    OpenQuote,
    CloseQuote,
    NoOpenQuote,
    NoCloseQuote,
}

/// The side to which a box moves, so that text flows around it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Float {
    None,
    Left,
    Right,
    InlineStart,
    InlineEnd,
}

impl Float {
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "none" => Self::None,
            "left" => Self::Left,
            "right" => Self::Right,
            "inline-start" => Self::InlineStart,
            "inline-end" => Self::InlineEnd,
            _ => return None,
        })
    }

    /// Whether the box moves to the left. `rtl` is the direction of its
    /// container.
    #[must_use]
    pub const fn is_left(self, rtl: bool) -> bool {
        match self {
            Self::None | Self::Left => true,
            Self::Right => false,
            Self::InlineStart => !rtl,
            Self::InlineEnd => rtl,
        }
    }
}

/// The floating boxes that something has to be below.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Clear {
    #[default]
    None,
    Left,
    Right,
    Both,
    InlineStart,
    InlineEnd,
}

impl Clear {
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "none" => Self::None,
            "left" => Self::Left,
            "right" => Self::Right,
            "both" => Self::Both,
            "inline-start" => Self::InlineStart,
            "inline-end" => Self::InlineEnd,
            _ => return None,
        })
    }

    /// Whether boxes on the left and on the right matter. `rtl` is the direction
    /// of the container.
    #[must_use]
    pub const fn sides(self, rtl: bool) -> (bool, bool) {
        match self {
            Self::None => (false, false),
            Self::Left => (true, false),
            Self::Right => (false, true),
            Self::Both => (true, true),
            Self::InlineStart => (!rtl, rtl),
            Self::InlineEnd => (rtl, !rtl),
        }
    }
}

/// Computed width/height value. Percentages are preserved until layout.
#[derive(Clone, Debug, PartialEq)]
pub enum Size {
    Auto,
    Px(f32),
    Percent(f32),
    /// Contains a percentage.
    Calc(Calc),
    /// Depends on the content. Only widths have this; heights are `Auto` then.
    Content(ContentSize),
}

/// A width that depends on the content of a box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentSize {
    /// `min-content`: lines end wherever they can.
    Min,
    /// `max-content`: no line has to wrap.
    Max,
    /// `fit-content`: like `Max`, but not wider than the container.
    Fit,
}

impl ContentSize {
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "min-content" => Self::Min,
            "max-content" => Self::Max,
            "fit-content" => Self::Fit,
            _ => return None,
        })
    }
}

/// What `width`, `height`, and their limits refer to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxSizing {
    /// The content alone.
    ContentBox,
    /// The content together with padding and border.
    BorderBox,
}

impl BoxSizing {
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "content-box" => Self::ContentBox,
            "border-box" => Self::BorderBox,
            _ => return None,
        })
    }
}

/// Computed margin value.
#[derive(Clone, Debug, PartialEq)]
pub enum MarginValue {
    Auto,
    Px(f32),
    Percent(f32),
    /// Contains a percentage.
    Calc(Calc),
}

/// Computed padding/gap value.
#[derive(Clone, Debug, PartialEq)]
pub enum PaddingValue {
    Px(f32),
    Percent(f32),
    /// Contains a percentage.
    Calc(Calc),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BorderStyle {
    None,
    Hidden,
    Dotted,
    Dashed,
    Solid,
    Double,
    Groove,
    Ridge,
    Inset,
    Outset,
}

impl BorderStyle {
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "none" => Self::None,
            "hidden" => Self::Hidden,
            "dotted" => Self::Dotted,
            "dashed" => Self::Dashed,
            "solid" => Self::Solid,
            "double" => Self::Double,
            "groove" => Self::Groove,
            "ridge" => Self::Ridge,
            "inset" => Self::Inset,
            "outset" => Self::Outset,
            _ => return None,
        })
    }

    #[must_use]
    pub const fn suppresses_width(self) -> bool {
        matches!(self, Self::None | Self::Hidden)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontStyle {
    Normal,
    Italic,
    Oblique,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineHeight {
    Normal,
    Number(f32),
    Px(f32),
}

/// Lines requested by `text-decoration` on the element itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextDecorationLine {
    pub underline: bool,
    pub line_through: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Right,
    Center,
    Justify,
    Start,
    End,
    /// `-webkit-left`, `-webkit-right` and `-webkit-center`, which HTML's
    /// `align` attribute and `<center>` stand for. Like the plain keywords, but
    /// they also align block-level children that are narrower than their parent.
    LegacyLeft,
    LegacyRight,
    LegacyCenter,
}

impl TextAlign {
    #[must_use]
    pub const fn is_legacy(self) -> bool {
        matches!(
            self,
            Self::LegacyLeft | Self::LegacyRight | Self::LegacyCenter
        )
    }
}

/// Direction in which text starts and boxes are placed next to each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Ltr,
    Rtl,
}

impl Direction {
    #[must_use]
    pub const fn is_rtl(self) -> bool {
        matches!(self, Self::Rtl)
    }
}

/// How the text of an element takes part in the bidirectional algorithm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnicodeBidi {
    Normal,
    Embed,
    Isolate,
    BidiOverride,
    IsolateOverride,
    Plaintext,
}

/// `vertical-align`, which only affects table cells so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerticalAlign {
    Baseline,
    Top,
    Middle,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BorderCollapse {
    Separate,
    Collapse,
}

/// `border-spacing` in CSS pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BorderSpacing {
    pub horizontal: f32,
    pub vertical: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListStyleType {
    None,
    Disc,
    Circle,
    Square,
    Decimal,
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,
}

impl ListStyleType {
    /// Counter styles that are not supported are shown as `decimal`.
    #[must_use]
    pub fn parse(name: &str) -> Self {
        match name.to_ascii_lowercase().as_str() {
            "none" => Self::None,
            "disc" => Self::Disc,
            "circle" => Self::Circle,
            "square" => Self::Square,
            "lower-alpha" | "lower-latin" => Self::LowerAlpha,
            "upper-alpha" | "upper-latin" => Self::UpperAlpha,
            "lower-roman" => Self::LowerRoman,
            "upper-roman" => Self::UpperRoman,
            _ => Self::Decimal,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overflow {
    Visible,
    Hidden,
    Clip,
    Scroll,
    Auto,
}

impl Overflow {
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "visible" => Self::Visible,
            "hidden" => Self::Hidden,
            "clip" => Self::Clip,
            "scroll" => Self::Scroll,
            "auto" => Self::Auto,
            _ => return None,
        })
    }
}

/// How white space in text is shown, and whether lines wrap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WhiteSpace {
    Normal,
    NoWrap,
    Pre,
    PreWrap,
    PreLine,
}

impl WhiteSpace {
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "normal" => Self::Normal,
            "nowrap" => Self::NoWrap,
            "pre" => Self::Pre,
            // The difference is where spaces at the end of a line go.
            "pre-wrap" | "break-spaces" | "-moz-pre-wrap" => Self::PreWrap,
            "pre-line" => Self::PreLine,
            _ => return None,
        })
    }

    /// Whether lines wrap when they are too long.
    #[must_use]
    pub const fn wraps(self) -> bool {
        !matches!(self, Self::NoWrap | Self::Pre)
    }

    /// Whether spaces and tabs are kept.
    #[must_use]
    pub const fn keeps_spaces(self) -> bool {
        matches!(self, Self::Pre | Self::PreWrap)
    }

    /// Whether a line feed ends the line.
    #[must_use]
    pub const fn keeps_line_feeds(self) -> bool {
        !matches!(self, Self::Normal | Self::NoWrap)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlexDirection {
    Row,
    RowReverse,
    Column,
    ColumnReverse,
}

impl FlexDirection {
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "row" => Self::Row,
            "row-reverse" => Self::RowReverse,
            "column" => Self::Column,
            "column-reverse" => Self::ColumnReverse,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlexWrap {
    NoWrap,
    Wrap,
    WrapReverse,
}

impl FlexWrap {
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "nowrap" => Self::NoWrap,
            "wrap" => Self::Wrap,
            "wrap-reverse" => Self::WrapReverse,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JustifyContent {
    FlexStart,
    FlexEnd,
    Center,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
    Start,
    End,
    Left,
    Right,
    Stretch,
}

impl JustifyContent {
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "flex-start" => Self::FlexStart,
            "flex-end" => Self::FlexEnd,
            "center" => Self::Center,
            "space-between" => Self::SpaceBetween,
            "space-around" => Self::SpaceAround,
            "space-evenly" => Self::SpaceEvenly,
            "start" => Self::Start,
            "end" => Self::End,
            "left" => Self::Left,
            "right" => Self::Right,
            "stretch" => Self::Stretch,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignItems {
    Stretch,
    FlexStart,
    FlexEnd,
    Center,
    Baseline,
    Start,
    End,
}

impl AlignItems {
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "stretch" => Self::Stretch,
            "flex-start" => Self::FlexStart,
            "flex-end" => Self::FlexEnd,
            "center" => Self::Center,
            "baseline" => Self::Baseline,
            "start" => Self::Start,
            "end" => Self::End,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignSelf {
    Auto,
    Stretch,
    FlexStart,
    FlexEnd,
    Center,
    Baseline,
    Start,
    End,
}

impl AlignSelf {
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("auto") {
            return Some(Self::Auto);
        }
        Some(match AlignItems::parse(name)? {
            AlignItems::Stretch => Self::Stretch,
            AlignItems::FlexStart => Self::FlexStart,
            AlignItems::FlexEnd => Self::FlexEnd,
            AlignItems::Center => Self::Center,
            AlignItems::Baseline => Self::Baseline,
            AlignItems::Start => Self::Start,
            AlignItems::End => Self::End,
        })
    }
}

/// Computed flex-basis.
#[derive(Clone, Debug, PartialEq)]
pub enum FlexBasis {
    Auto,
    Content,
    Px(f32),
    Percent(f32),
    /// Contains a percentage.
    Calc(Calc),
}

/// A single grid track size.
#[derive(Clone, Debug, PartialEq)]
pub enum TrackSize {
    Px(f32),
    Percent(f32),
    /// Contains a percentage.
    Calc(Calc),
    Fr(f32),
    Auto,
    MinContent,
    MaxContent,
}

/// `grid-template-columns` / `grid-template-rows`.
#[derive(Clone, Debug, PartialEq)]
pub enum GridTemplate {
    None,
    Tracks(Vec<TrackSize>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridAutoFlow {
    Row,
    Column,
    RowDense,
    ColumnDense,
}

/// `aspect-ratio`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AspectRatio {
    /// Whether the natural ratio of an image counts more than `ratio`. Then the
    /// ratio always applies to the content, whatever `box-sizing` says.
    pub auto: bool,
    /// Width and height as they are written. Not negative.
    pub ratio: Option<[f32; 2]>,
}

impl AspectRatio {
    /// The initial value.
    pub const AUTO: Self = Self {
        auto: true,
        ratio: None,
    };

    /// Width divided by height. `None` if there is no usable ratio.
    #[must_use]
    pub fn value(self) -> Option<f32> {
        let [width, height] = self.ratio?;
        let value = width / height;
        (value.is_finite() && value > 0.0).then_some(value)
    }
}

/// How an image fits into the box of its element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectFit {
    /// Stretch it to the size of the box.
    Fill,
    Contain,
    Cover,
    /// Keep the natural size.
    None,
    /// Whatever is smaller of `Contain` and `None`.
    ScaleDown,
}

impl ObjectFit {
    pub(crate) fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "fill" => Self::Fill,
            "contain" => Self::Contain,
            "cover" => Self::Cover,
            "none" => Self::None,
            "scale-down" => Self::ScaleDown,
            _ => return None,
        })
    }
}

/// Computed style of a single element.
#[derive(Clone, Debug, PartialEq)]
pub struct ComputedStyle {
    pub display: Display,
    pub position: Position,
    /// `None` for absolutely positioned elements. Flex and grid items ignore it.
    pub float: Float,
    pub clear: Clear,
    /// `clear` of the `::after` pseudo-element, which otherwise is not
    /// supported. Many pages use it to make an element enclose its floats.
    pub clear_after: Clear,
    /// Inset offsets used by positioned layout. `Auto` keeps the static
    /// position on that side.
    pub top: MarginValue,
    pub right: MarginValue,
    pub bottom: MarginValue,
    pub left: MarginValue,
    pub color: Color,
    pub background_color: Color,
    pub background: Arc<ImageLayers>,
    /// Images that hide the element, with its content, where they are
    /// transparent.
    pub mask: Arc<ImageLayers>,
    /// Whether the element's own content shows. Its children can differ.
    pub visible: bool,
    /// Whether the element's own content can be below the mouse pointer. Its
    /// children can differ.
    pub catches_pointer: bool,
    /// Whether the browser draws a checkbox, a radio button, or the arrow of a
    /// list. Otherwise only the stylesheet decides on their look.
    pub native_appearance: bool,
    /// Whether an element that has the focus gets a frame. Its color and width
    /// are always the same.
    pub shows_focus: bool,
    /// `None` stands for `auto`. Only matters for positioned elements and for
    /// flex and grid items.
    pub z_index: Option<i32>,
    /// The part of `transform` that is supported: distances by which the element
    /// is moved after layout, in turn. `None` stands for `none`.
    pub transform: Option<Vec<[MarginValue; 2]>>,
    /// Like `transform`, for the `translate` property.
    pub translate: Option<Vec<[MarginValue; 2]>>,
    /// From 0, invisible, to 1. Applies to the element and its content as a whole.
    pub opacity: f32,
    pub width: Size,
    pub height: Size,
    /// `Size::Auto` is treated as zero.
    pub min_width: Size,
    /// `Size::Auto` stands for `none`.
    pub max_width: Size,
    /// `Size::Auto` is treated as zero.
    pub min_height: Size,
    /// `Size::Auto` stands for `none`.
    pub max_height: Size,
    pub aspect_ratio: AspectRatio,
    pub object_fit: ObjectFit,
    /// Where an image is in the box of its element, horizontally and vertically.
    pub object_position: [ImagePosition; 2],
    pub box_sizing: BoxSizing,
    pub margin_top: MarginValue,
    pub margin_right: MarginValue,
    pub margin_bottom: MarginValue,
    pub margin_left: MarginValue,
    pub padding_top: PaddingValue,
    pub padding_right: PaddingValue,
    pub padding_bottom: PaddingValue,
    pub padding_left: PaddingValue,
    pub border_top_width: f32,
    pub border_right_width: f32,
    pub border_bottom_width: f32,
    pub border_left_width: f32,
    pub border_top_style: BorderStyle,
    pub border_right_style: BorderStyle,
    pub border_bottom_style: BorderStyle,
    pub border_left_style: BorderStyle,
    pub border_top_color: Color,
    pub border_right_color: Color,
    pub border_bottom_color: Color,
    pub border_left_color: Color,
    /// Horizontal and vertical radii of the corners, clockwise from the top left
    /// one. Percentages refer to the border box.
    pub border_radii: [[PaddingValue; 2]; 4],
    /// The shadows of the box, starting with the topmost one.
    pub box_shadow: Vec<BoxShadow>,
    /// The generated content of a `::before` or `::after` box. `None` stands
    /// for `content: none` or `normal`, which generate no box. On a normal
    /// element this is only reported to scripts; the property does not
    /// replace the element's children here.
    pub content: Option<Vec<ContentPart>>,
    pub font_family: Vec<String>,
    pub font_size: f32,
    pub font_weight: u16,
    pub font_style: FontStyle,
    pub line_height: LineHeight,
    pub text_align: TextAlign,
    pub white_space: WhiteSpace,
    pub direction: Direction,
    pub unicode_bidi: UnicodeBidi,
    pub vertical_align: VerticalAlign,
    pub border_collapse: BorderCollapse,
    pub border_spacing: BorderSpacing,
    pub list_style_type: ListStyleType,
    pub text_decoration_line: TextDecorationLine,
    /// The element whose underline applies to this element's text: itself or
    /// the closest underlined ancestor that decorates it.
    pub underline: Option<NodeId>,
    /// Like `underline`, for `line-through`.
    pub line_through: Option<NodeId>,
    pub overflow_x: Overflow,
    pub overflow_y: Overflow,
    pub flex_direction: FlexDirection,
    pub flex_wrap: FlexWrap,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub flex_basis: FlexBasis,
    pub justify_content: JustifyContent,
    pub align_items: AlignItems,
    pub align_self: AlignSelf,
    pub order: i32,
    pub grid_template_columns: GridTemplate,
    pub grid_template_rows: GridTemplate,
    pub grid_auto_flow: GridAutoFlow,
    pub row_gap: PaddingValue,
    pub column_gap: PaddingValue,
    /// Resolved custom properties inherited from ancestors plus own values.
    pub custom_properties: Arc<BTreeMap<String, String>>,
}

impl ComputedStyle {
    /// Whether the element is moved or changed in shape after layout.
    #[must_use]
    pub const fn has_transform(&self) -> bool {
        self.transform.is_some() || self.translate.is_some()
    }

    /// Whether absolutely positioned descendants refer to the element.
    #[must_use]
    pub fn contains_absolute(&self) -> bool {
        self.position != Position::Static || self.contains_fixed()
    }

    /// Whether descendants with a fixed position refer to the element.
    #[must_use]
    pub fn contains_fixed(&self) -> bool {
        self.has_transform() && self.display != Display::Inline
    }

    /// Initial style values before cascade resolution (HTML's default `display`
    /// is `inline`; the user-agent stylesheet applies block defaults). Border
    /// widths start at the CSS initial `medium` (3px) and are normalized to
    /// zero when the resolved border style is `none`/`hidden`.
    #[must_use]
    pub fn initial() -> Self {
        Self {
            display: Display::Inline,
            position: Position::Static,
            float: Float::None,
            clear: Clear::None,
            clear_after: Clear::None,
            top: MarginValue::Auto,
            right: MarginValue::Auto,
            bottom: MarginValue::Auto,
            left: MarginValue::Auto,
            color: Color::BLACK,
            background_color: Color::TRANSPARENT,
            background: ImageLayers::initial(LayerKind::Background),
            mask: ImageLayers::initial(LayerKind::Mask),
            visible: true,
            catches_pointer: true,
            native_appearance: true,
            shows_focus: true,
            z_index: None,
            transform: None,
            translate: None,
            opacity: 1.0,
            width: Size::Auto,
            height: Size::Auto,
            min_width: Size::Auto,
            max_width: Size::Auto,
            min_height: Size::Auto,
            max_height: Size::Auto,
            aspect_ratio: AspectRatio::AUTO,
            object_fit: ObjectFit::Fill,
            object_position: [ImagePosition::CENTER, ImagePosition::CENTER],
            box_sizing: BoxSizing::ContentBox,
            margin_top: MarginValue::Px(0.0),
            margin_right: MarginValue::Px(0.0),
            margin_bottom: MarginValue::Px(0.0),
            margin_left: MarginValue::Px(0.0),
            padding_top: PaddingValue::Px(0.0),
            padding_right: PaddingValue::Px(0.0),
            padding_bottom: PaddingValue::Px(0.0),
            padding_left: PaddingValue::Px(0.0),
            border_top_width: 3.0,
            border_right_width: 3.0,
            border_bottom_width: 3.0,
            border_left_width: 3.0,
            border_top_style: BorderStyle::None,
            border_right_style: BorderStyle::None,
            border_bottom_style: BorderStyle::None,
            border_left_style: BorderStyle::None,
            border_top_color: Color::BLACK,
            border_right_color: Color::BLACK,
            border_bottom_color: Color::BLACK,
            border_left_color: Color::BLACK,
            border_radii: [const { [PaddingValue::Px(0.0), PaddingValue::Px(0.0)] }; 4],
            box_shadow: Vec::new(),
            content: None,
            font_family: vec!["serif".to_owned()],
            font_size: 16.0,
            font_weight: 400,
            font_style: FontStyle::Normal,
            line_height: LineHeight::Normal,
            text_align: TextAlign::Start,
            white_space: WhiteSpace::Normal,
            direction: Direction::Ltr,
            unicode_bidi: UnicodeBidi::Normal,
            vertical_align: VerticalAlign::Baseline,
            border_collapse: BorderCollapse::Separate,
            border_spacing: BorderSpacing::default(),
            list_style_type: ListStyleType::Disc,
            text_decoration_line: TextDecorationLine::default(),
            underline: None,
            line_through: None,
            overflow_x: Overflow::Visible,
            overflow_y: Overflow::Visible,
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::NoWrap,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: FlexBasis::Auto,
            justify_content: JustifyContent::FlexStart,
            align_items: AlignItems::Stretch,
            align_self: AlignSelf::Auto,
            order: 0,
            grid_template_columns: GridTemplate::None,
            grid_template_rows: GridTemplate::None,
            grid_auto_flow: GridAutoFlow::Row,
            row_gap: PaddingValue::Px(0.0),
            column_gap: PaddingValue::Px(0.0),
            custom_properties: Arc::default(),
        }
    }
}
