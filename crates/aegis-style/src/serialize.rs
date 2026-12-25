//! Computed values as CSS text, for `getComputedStyle`.

use aegis_css::{Calc, Color};

use crate::computed::{
    AlignItems, AlignSelf, AspectRatio, BorderCollapse, BorderStyle, BoxSizing, Clear,
    ComputedStyle, ContentPart, ContentSize, Direction, Display, FlexBasis, FlexDirection,
    FlexWrap, Float, FontStyle, GridAutoFlow, GridTemplate, JustifyContent, LineHeight,
    ListStyleType, MarginValue, ObjectFit, Overflow, PaddingValue, Position, Size, TextAlign,
    TrackSize, UnicodeBidi, VerticalAlign, WhiteSpace,
};
use crate::gradient::{Gradient, GradientShape, GradientSize, GradientStop};
use crate::layers::{BoxArea, ImageLayers, ImagePosition, ImageRepeat, ImageSize, LayerImage};
use crate::shadow::BoxShadow;

/// Longhands with a value of their own, in alphabetical order.
pub const COMPUTED_PROPERTIES: &[&str] = &[
    "align-items",
    "align-self",
    "aspect-ratio",
    "background-clip",
    "background-color",
    "background-image",
    "background-origin",
    "background-position",
    "background-repeat",
    "background-size",
    "border-bottom-color",
    "border-bottom-left-radius",
    "border-bottom-right-radius",
    "border-bottom-style",
    "border-bottom-width",
    "border-collapse",
    "border-left-color",
    "border-left-style",
    "border-left-width",
    "border-right-color",
    "border-right-style",
    "border-right-width",
    "border-spacing",
    "border-top-color",
    "border-top-left-radius",
    "border-top-right-radius",
    "border-top-style",
    "border-top-width",
    "bottom",
    "box-shadow",
    "box-sizing",
    "clear",
    "color",
    "column-gap",
    "content",
    "direction",
    "display",
    "flex-basis",
    "flex-direction",
    "flex-grow",
    "flex-shrink",
    "flex-wrap",
    "float",
    "font-family",
    "font-size",
    "font-style",
    "font-weight",
    "grid-auto-flow",
    "grid-template-columns",
    "grid-template-rows",
    "height",
    "justify-content",
    "left",
    "line-height",
    "list-style-type",
    "margin-bottom",
    "margin-left",
    "margin-right",
    "margin-top",
    "mask-image",
    "max-height",
    "max-width",
    "min-height",
    "min-width",
    "object-fit",
    "object-position",
    "opacity",
    "order",
    "overflow-x",
    "overflow-y",
    "padding-bottom",
    "padding-left",
    "padding-right",
    "padding-top",
    "pointer-events",
    "position",
    "right",
    "row-gap",
    "text-align",
    "text-decoration-line",
    "top",
    "transform",
    "translate",
    "unicode-bidi",
    "vertical-align",
    "visibility",
    "white-space",
    "width",
    "z-index",
];

/// Properties that change nothing in this engine. Scripts see the initial value,
/// because that is how the page looks.
const WITHOUT_EFFECT: &[(&str, &str)] = &[
    ("animation-delay", "0s"),
    ("animation-duration", "0s"),
    ("animation-name", "none"),
    ("backdrop-filter", "none"),
    ("background-attachment", "scroll"),
    ("clip-path", "none"),
    ("contain", "none"),
    ("cursor", "auto"),
    ("filter", "none"),
    ("letter-spacing", "normal"),
    ("outline-width", "0px"),
    ("perspective", "none"),
    ("resize", "none"),
    ("rotate", "none"),
    ("scale", "none"),
    ("scroll-behavior", "auto"),
    ("text-indent", "0px"),
    ("text-overflow", "clip"),
    ("text-shadow", "none"),
    ("text-transform", "none"),
    ("touch-action", "auto"),
    ("transition-delay", "0s"),
    ("transition-duration", "0s"),
    ("transition-property", "all"),
    ("user-select", "auto"),
    ("will-change", "auto"),
    ("word-spacing", "0px"),
    ("writing-mode", "horizontal-tb"),
    ("zoom", "1"),
];

/// What layout made of an element, in CSS pixels. Sides start at the top and go
/// clockwise.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UsedSizes {
    /// Whether `width` and `height` apply to the element, which is not the case
    /// for the text of a line.
    pub has_size: bool,
    /// Width and height of the content.
    pub content: [f32; 2],
    /// Width and height with padding and border.
    pub border_box: [f32; 2],
    pub margin: [f32; 4],
    pub padding: [f32; 4],
}

impl ComputedStyle {
    /// The value of a property as scripts see it. `None` for unknown properties.
    ///
    /// Lengths are in pixels where `used` tells the result of the layout. Without
    /// it, an element has no box, and percentages stay as they are.
    #[must_use]
    pub fn css_value(&self, property: &str, used: Option<&UsedSizes>) -> Option<String> {
        if property.starts_with("--") {
            let value = self.custom_properties.get(property)?;
            return Some(value.trim().to_owned());
        }
        if let Some(value) = self.shorthand_value(property, used) {
            return Some(value);
        }
        if let Some((_, value)) = WITHOUT_EFFECT.iter().find(|(name, _)| *name == property) {
            return Some((*value).to_owned());
        }
        let sized = used.filter(|used| used.has_size);
        let side = |suffix: &str| side_index(property, suffix);
        if let Some(index) = side("margin-") {
            let value = match index {
                0 => &self.margin_top,
                1 => &self.margin_right,
                2 => &self.margin_bottom,
                _ => &self.margin_left,
            };
            return Some(sized.map_or_else(|| margin(value), |used| px(used.margin[index])));
        }
        if let Some(index) = side("padding-") {
            let value = match index {
                0 => &self.padding_top,
                1 => &self.padding_right,
                2 => &self.padding_bottom,
                _ => &self.padding_left,
            };
            return Some(sized.map_or_else(|| padding(value), |used| px(used.padding[index])));
        }
        let corner = property.strip_prefix("border-");
        if let Some(corner) = corner.and_then(|name| name.strip_suffix("-radius")) {
            const CORNERS: [&str; 4] = ["top-left", "top-right", "bottom-right", "bottom-left"];
            let index = CORNERS.iter().position(|name| *name == corner)?;
            let [x, y] = self.border_radii[index].each_ref().map(padding);
            return Some(if x == y { x } else { format!("{x} {y}") });
        }
        Some(match property {
            "align-items" => align_items(self.align_items).into(),
            "align-self" => align_self(self.align_self).into(),
            "aspect-ratio" => {
                let AspectRatio { auto, ratio } = self.aspect_ratio;
                let ratio = ratio.map(|[width, height]| format!("{width} / {height}"));
                match (auto, ratio) {
                    (true, Some(ratio)) => format!("auto {ratio}"),
                    (_, ratio) => ratio.unwrap_or_else(|| "auto".into()),
                }
            }
            "background-clip" => layers(&self.background, |layer| area(layer.clip).into()),
            "background-color" => color(self.background_color),
            "background-image" => layer_images(&self.background),
            "background-origin" => layers(&self.background, |layer| area(layer.origin).into()),
            "background-position" => layers(&self.background, |layer| {
                layer.position.map(image_position).join(" ")
            }),
            "background-repeat" => layers(&self.background, |layer| {
                let [x, y] = layer.repeat.map(repeat);
                if x == y { x.into() } else { format!("{x} {y}") }
            }),
            "background-size" => layers(&self.background, |layer| match layer.size {
                ImageSize::Cover => "cover".into(),
                ImageSize::Contain => "contain".into(),
                ImageSize::Explicit(Size::Auto, Size::Auto) => "auto".into(),
                ImageSize::Explicit(width, height) => {
                    format!("{} {}", size(width, "auto"), size(height, "auto"))
                }
            }),
            "border-bottom-color" => color(self.border_bottom_color),
            "border-bottom-style" => border_style(self.border_bottom_style).into(),
            "border-bottom-width" => px(self.border_bottom_width),
            "border-collapse" => match self.border_collapse {
                BorderCollapse::Separate => "separate",
                BorderCollapse::Collapse => "collapse",
            }
            .into(),
            "border-left-color" => color(self.border_left_color),
            "border-left-style" => border_style(self.border_left_style).into(),
            "border-left-width" => px(self.border_left_width),
            "border-right-color" => color(self.border_right_color),
            "border-right-style" => border_style(self.border_right_style).into(),
            "border-right-width" => px(self.border_right_width),
            "border-spacing" => {
                let spacing = self.border_spacing;
                format!("{} {}", px(spacing.horizontal), px(spacing.vertical))
            }
            "border-top-color" => color(self.border_top_color),
            "border-top-style" => border_style(self.border_top_style).into(),
            "border-top-width" => px(self.border_top_width),
            "bottom" => margin(&self.bottom),
            "box-shadow" if self.box_shadow.is_empty() => "none".into(),
            "box-shadow" => {
                let shadow = |shadow: &BoxShadow| {
                    let lengths = [shadow.x, shadow.y, shadow.blur, shadow.spread].map(px);
                    let inset = if shadow.inset { " inset" } else { "" };
                    format!("{} {}{inset}", color(shadow.color), lengths.join(" "))
                };
                list(self.box_shadow.iter().map(shadow))
            }
            "box-sizing" => match self.box_sizing {
                BoxSizing::ContentBox => "content-box",
                BoxSizing::BorderBox => "border-box",
            }
            .into(),
            "clear" => clear(self.clear).into(),
            "color" => color(self.color),
            "column-gap" => padding(&self.column_gap),
            "content" => content(self),
            "direction" => match self.direction {
                Direction::Ltr => "ltr",
                Direction::Rtl => "rtl",
            }
            .into(),
            "display" => display(self.display).into(),
            "flex-basis" => match &self.flex_basis {
                FlexBasis::Auto => "auto".into(),
                FlexBasis::Content => "content".into(),
                FlexBasis::Px(value) => px(*value),
                FlexBasis::Percent(value) => percent(*value),
                FlexBasis::Calc(value) => calc(value),
            },
            "flex-direction" => flex_direction(self.flex_direction).into(),
            "flex-grow" => number(self.flex_grow),
            "flex-shrink" => number(self.flex_shrink),
            "flex-wrap" => match self.flex_wrap {
                FlexWrap::NoWrap => "nowrap",
                FlexWrap::Wrap => "wrap",
                FlexWrap::WrapReverse => "wrap-reverse",
            }
            .into(),
            "float" => float(self.float).into(),
            "font-family" => {
                let names: Vec<_> = self.font_family.iter().map(|it| family(it)).collect();
                names.join(", ")
            }
            "font-size" => px(self.font_size),
            "font-style" => match self.font_style {
                FontStyle::Normal => "normal",
                FontStyle::Italic => "italic",
                FontStyle::Oblique => "oblique",
            }
            .into(),
            "font-weight" => self.font_weight.to_string(),
            "grid-auto-flow" => match self.grid_auto_flow {
                GridAutoFlow::Row => "row",
                GridAutoFlow::Column => "column",
                GridAutoFlow::RowDense => "row dense",
                GridAutoFlow::ColumnDense => "column dense",
            }
            .into(),
            "grid-template-columns" => grid_template(&self.grid_template_columns),
            "grid-template-rows" => grid_template(&self.grid_template_rows),
            "height" => self.used_side(1, sized),
            "justify-content" => justify_content(self.justify_content).into(),
            "left" => margin(&self.left),
            "line-height" => match self.line_height {
                LineHeight::Normal => "normal".into(),
                LineHeight::Number(value) => px(value * self.font_size),
                LineHeight::Px(value) => px(value),
            },
            "list-style-type" => list_style_type(self.list_style_type).into(),
            "mask-image" | "-webkit-mask-image" => layer_images(&self.mask),
            "max-height" => size(&self.max_height, "none"),
            "max-width" => size(&self.max_width, "none"),
            "min-height" => size(&self.min_height, "auto"),
            "min-width" => size(&self.min_width, "auto"),
            "object-fit" => match self.object_fit {
                ObjectFit::Fill => "fill",
                ObjectFit::Contain => "contain",
                ObjectFit::Cover => "cover",
                ObjectFit::None => "none",
                ObjectFit::ScaleDown => "scale-down",
            }
            .into(),
            "object-position" => self
                .object_position
                .each_ref()
                .map(image_position)
                .join(" "),
            "opacity" => number(self.opacity),
            "order" => self.order.to_string(),
            "overflow-x" => overflow(self.overflow_x).into(),
            "overflow-y" => overflow(self.overflow_y).into(),
            "pointer-events" => if self.catches_pointer { "auto" } else { "none" }.into(),
            "position" => position(self.position).into(),
            "right" => margin(&self.right),
            "row-gap" => padding(&self.row_gap),
            "text-align" => text_align(self.text_align).into(),
            "text-decoration-line" => {
                let line = self.text_decoration_line;
                match (line.underline, line.line_through) {
                    (true, true) => "underline line-through",
                    (true, false) => "underline",
                    (false, true) => "line-through",
                    (false, false) => "none",
                }
                .into()
            }
            "top" => margin(&self.top),
            "transform" => match &self.transform {
                None => "none".into(),
                Some(steps) => {
                    let [x, y] = moved(steps, used);
                    format!("matrix(1, 0, 0, 1, {}, {})", number(x), number(y))
                }
            },
            "translate" => match &self.translate {
                None => "none".into(),
                Some(steps) => {
                    let steps = steps.iter().map(|[x, y]| {
                        if *y == MarginValue::Px(0.0) {
                            margin(x)
                        } else {
                            format!("{} {}", margin(x), margin(y))
                        }
                    });
                    steps.collect::<Vec<_>>().join(" ")
                }
            },
            "unicode-bidi" => match self.unicode_bidi {
                UnicodeBidi::Normal => "normal",
                UnicodeBidi::Embed => "embed",
                UnicodeBidi::Isolate => "isolate",
                UnicodeBidi::BidiOverride => "bidi-override",
                UnicodeBidi::IsolateOverride => "isolate-override",
                UnicodeBidi::Plaintext => "plaintext",
            }
            .into(),
            "vertical-align" => match self.vertical_align {
                VerticalAlign::Baseline => "baseline",
                VerticalAlign::Top => "top",
                VerticalAlign::Middle => "middle",
                VerticalAlign::Bottom => "bottom",
            }
            .into(),
            "visibility" => if self.visible { "visible" } else { "hidden" }.into(),
            "white-space" => match self.white_space {
                WhiteSpace::Normal => "normal",
                WhiteSpace::NoWrap => "nowrap",
                WhiteSpace::Pre => "pre",
                WhiteSpace::PreWrap => "pre-wrap",
                WhiteSpace::PreLine => "pre-line",
            }
            .into(),
            "width" => self.used_side(0, sized),
            "z-index" => self
                .z_index
                .map_or_else(|| "auto".into(), |value| value.to_string()),
            _ => return None,
        })
    }

    /// The value of a property that stands for several others.
    fn shorthand_value(&self, property: &str, used: Option<&UsedSizes>) -> Option<String> {
        const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];
        let value = |name: &str| self.css_value(name, used);
        let sides = |prefix: &str, suffix: &str| {
            let sides = SIDES.map(|side| value(&format!("{prefix}{side}{suffix}")));
            let [top, right, bottom, left] = sides;
            Some(join_sides([top?, right?, bottom?, left?]))
        };
        let joined = |names: &[&str]| {
            let values: Option<Vec<String>> = names.iter().map(|name| value(name)).collect();
            Some(values?.join(" "))
        };
        match property {
            "margin" => sides("margin-", ""),
            "padding" => sides("padding-", ""),
            "inset" => sides("", ""),
            "border-width" => sides("border-", "-width"),
            "border-style" => sides("border-", "-style"),
            "border-color" => sides("border-", "-color"),
            "border-radius" => {
                let [x, y] = [0, 1].map(|axis| {
                    let radii = self.border_radii.each_ref();
                    join_sides(radii.map(|radii| padding(&radii[axis])))
                });
                Some(if x == y { x } else { format!("{x} / {y}") })
            }
            "border-top" | "border-right" | "border-bottom" | "border-left" => {
                let part = |part| value(&format!("{property}-{part}"));
                Some(format!(
                    "{} {} {}",
                    part("width")?,
                    part("style")?,
                    part("color")?
                ))
            }
            "border" => {
                // Different sides have no common value.
                let top = value("border-top")?;
                let is_same = SIDES
                    .iter()
                    .all(|side| value(&format!("border-{side}")).as_ref() == Some(&top));
                Some(if is_same { top } else { String::new() })
            }
            "overflow" => {
                let (x, y) = (overflow(self.overflow_x), overflow(self.overflow_y));
                Some(if x == y { x.into() } else { format!("{x} {y}") })
            }
            "gap" | "grid-gap" => {
                let (row, column) = (value("row-gap")?, value("column-gap")?);
                Some(if row == column {
                    row
                } else {
                    format!("{row} {column}")
                })
            }
            "flex" => joined(&["flex-grow", "flex-shrink", "flex-basis"]),
            "flex-flow" => joined(&["flex-direction", "flex-wrap"]),
            "text-decoration" => value("text-decoration-line"),
            _ => None,
        }
    }

    fn used_side(&self, side: usize, used: Option<&UsedSizes>) -> String {
        match (used, self.box_sizing) {
            (Some(used), BoxSizing::ContentBox) => px(used.content[side]),
            (Some(used), BoxSizing::BorderBox) => px(used.border_box[side]),
            (None, _) if side == 0 => size(&self.width, "auto"),
            (None, _) => size(&self.height, "auto"),
        }
    }
}

/// The place of the side in names such as `margin-left`.
fn side_index(property: &str, prefix: &str) -> Option<usize> {
    let side = property.strip_prefix(prefix)?;
    ["top", "right", "bottom", "left"]
        .iter()
        .position(|name| *name == side)
}

fn join_sides([top, right, bottom, left]: [String; 4]) -> String {
    if right != left {
        format!("{top} {right} {bottom} {left}")
    } else if top != bottom {
        format!("{top} {right} {bottom}")
    } else if top != right {
        format!("{top} {right}")
    } else {
        top
    }
}

/// How far an element is moved. Percentages refer to its own size.
fn moved(steps: &[[MarginValue; 2]], used: Option<&UsedSizes>) -> [f32; 2] {
    let sides = used.map_or([0.0; 2], |used| used.border_box);
    [0, 1].map(|axis| {
        let steps = steps.iter().map(|step| match &step[axis] {
            MarginValue::Auto => 0.0,
            MarginValue::Px(value) => *value,
            MarginValue::Percent(value) => value / 100.0 * sides[axis],
            MarginValue::Calc(value) => value.resolve(sides[axis]),
        });
        steps.sum()
    })
}

fn number(value: f32) -> String {
    let rounded = (f64::from(value) * 1e4).round() / 1e4;
    // Without the sign of a negative zero.
    format!("{}", rounded + 0.0)
}

fn px(value: f32) -> String {
    format!("{}px", number(value))
}

fn percent(value: f32) -> String {
    format!("{}%", number(value))
}

fn calc(value: &Calc) -> String {
    let start = value.resolve(0.0);
    let part = value.resolve(100.0) - start;
    let sign = if start < 0.0 { '-' } else { '+' };
    format!("calc({} {sign} {})", percent(part), px(start.abs()))
}

fn size(value: &Size, auto: &str) -> String {
    match value {
        Size::Auto => auto.into(),
        Size::Px(value) => px(*value),
        Size::Percent(value) => percent(*value),
        Size::Calc(value) => calc(value),
        Size::Content(ContentSize::Min) => "min-content".into(),
        Size::Content(ContentSize::Max) => "max-content".into(),
        Size::Content(ContentSize::Fit) => "fit-content".into(),
    }
}

fn margin(value: &MarginValue) -> String {
    match value {
        MarginValue::Auto => "auto".into(),
        MarginValue::Px(value) => px(*value),
        MarginValue::Percent(value) => percent(*value),
        MarginValue::Calc(value) => calc(value),
    }
}

fn padding(value: &PaddingValue) -> String {
    match value {
        PaddingValue::Px(value) => px(*value),
        PaddingValue::Percent(value) => percent(*value),
        PaddingValue::Calc(value) => calc(value),
    }
}

fn color(value: Color) -> String {
    let Color { r, g, b, a } = value;
    if a == u8::MAX {
        return format!("rgb({r}, {g}, {b})");
    }
    // Two digits, unless they would stand for another value.
    let alpha = f64::from(a) / 255.0;
    let short = (alpha * 100.0).round() / 100.0;
    let is_exact = (short * 255.0).round() == f64::from(a);
    let alpha = if is_exact {
        short
    } else {
        (alpha * 1000.0).round() / 1000.0
    };
    format!("rgba({r}, {g}, {b}, {alpha})")
}

fn family(name: &str) -> String {
    let is_plain = name
        .chars()
        .all(|char| char.is_alphanumeric() || char == '-');
    if is_plain { name.into() } else { quoted(name) }
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The `content` value as it was written, with `normal` for no generated box.
fn content(style: &ComputedStyle) -> String {
    let Some(parts) = &style.content else {
        return "normal".into();
    };
    if parts.is_empty() {
        return quoted("");
    }
    parts
        .iter()
        .map(|part| match part {
            ContentPart::Text(text) => quoted(text),
            ContentPart::Attr { name, fallback } => {
                if fallback.is_empty() {
                    format!("attr({name})")
                } else {
                    format!("attr({name}, {})", quoted(fallback))
                }
            }
            ContentPart::Url(url) => format!("url({})", quoted(url)),
            ContentPart::Counter(name) => format!("counter({name})"),
            ContentPart::OpenQuote => "open-quote".into(),
            ContentPart::CloseQuote => "close-quote".into(),
            ContentPart::NoOpenQuote => "no-open-quote".into(),
            ContentPart::NoCloseQuote => "no-close-quote".into(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn layers(list: &ImageLayers, value: impl Fn(crate::layers::ImageLayer<'_>) -> String) -> String {
    self::list(list.iter().map(value))
}

fn list(values: impl Iterator<Item = String>) -> String {
    values.collect::<Vec<_>>().join(", ")
}

fn layer_images(list: &ImageLayers) -> String {
    layers(list, |layer| match layer.image {
        Some(LayerImage::Url(image)) => format!("url({})", quoted(&image.url)),
        Some(LayerImage::Gradient(value)) => gradient(value),
        None => "none".into(),
    })
}

fn gradient(value: &Gradient) -> String {
    let center = |center: &[ImagePosition; 2]| {
        let center = center.each_ref().map(image_position).join(" ");
        if center == "50% 50%" {
            None
        } else {
            Some(format!("at {center}"))
        }
    };
    // Default values are left out.
    let (name, start) = match &value.shape {
        GradientShape::Linear(180.0) => ("linear", vec![]),
        GradientShape::Linear(angle) => {
            let side = [(0.0, "to top"), (90.0, "to right"), (270.0, "to left")]
                .iter()
                .find(|(side, _)| side == angle);
            let angle = || format!("{}deg", number(*angle));
            let line = side.map_or_else(angle, |(_, name)| (*name).to_owned());
            ("linear", vec![Some(line)])
        }
        GradientShape::ToCorner { right, bottom } => {
            let vertical = if *bottom { "bottom" } else { "top" };
            let horizontal = if *right { "right" } else { "left" };
            ("linear", vec![Some(format!("to {vertical} {horizontal}"))])
        }
        GradientShape::Radial {
            is_circle,
            size,
            center: middle,
        } => {
            let circle = is_circle.then(|| "circle".to_owned());
            let (circle, size) = match size {
                GradientSize::ClosestSide => (circle, Some("closest-side".into())),
                GradientSize::FarthestSide => (circle, Some("farthest-side".into())),
                GradientSize::ClosestCorner => (circle, Some("closest-corner".into())),
                GradientSize::FarthestCorner => (circle, None),
                GradientSize::Radii([radius, _]) if *is_circle => (circle, Some(margin(radius))),
                GradientSize::Radii(radii) => (None, Some(radii.each_ref().map(margin).join(" "))),
            };
            ("radial", vec![circle, size, center(middle)])
        }
        GradientShape::Conic {
            from,
            center: middle,
        } => {
            let from = (*from != 0.0).then(|| format!("from {}deg", number(*from)));
            ("conic", vec![from, center(middle)])
        }
    };
    let start = start.into_iter().flatten().collect::<Vec<_>>().join(" ");
    let start = Some(start).filter(|start| !start.is_empty());
    let stops = value.stops.iter().map(|stop| match stop {
        GradientStop::Color(value, None) => color(*value),
        GradientStop::Color(value, Some(place)) => format!("{} {}", color(*value), margin(place)),
        GradientStop::Middle(place) => margin(place),
    });
    let repeating = if value.repeating { "repeating-" } else { "" };
    let parts = list(start.into_iter().chain(stops));
    format!("{repeating}{name}-gradient({parts})")
}

fn image_position(position: &ImagePosition) -> String {
    match (&position.offset, position.from_end) {
        (MarginValue::Percent(value), true) => percent(100.0 - value),
        (MarginValue::Px(value), true) => {
            let sign = if *value > 0.0 { '-' } else { '+' };
            format!("calc(100% {sign} {})", px(value.abs()))
        }
        (offset, _) => margin(offset),
    }
}

const fn repeat(value: ImageRepeat) -> &'static str {
    match value {
        ImageRepeat::Repeat => "repeat",
        ImageRepeat::NoRepeat => "no-repeat",
        ImageRepeat::Round => "round",
        ImageRepeat::Space => "space",
    }
}

const fn area(value: BoxArea) -> &'static str {
    match value {
        BoxArea::Border => "border-box",
        BoxArea::Padding => "padding-box",
        BoxArea::Content => "content-box",
    }
}

fn grid_template(template: &GridTemplate) -> String {
    let GridTemplate::Tracks(tracks) = template else {
        return "none".into();
    };
    let tracks = tracks.iter().map(|track| match track {
        TrackSize::Px(value) => px(*value),
        TrackSize::Percent(value) => percent(*value),
        TrackSize::Calc(value) => calc(value),
        TrackSize::Fr(value) => format!("{}fr", number(*value)),
        TrackSize::Auto => "auto".into(),
        TrackSize::MinContent => "min-content".into(),
        TrackSize::MaxContent => "max-content".into(),
    });
    tracks.collect::<Vec<_>>().join(" ")
}

const fn display(value: Display) -> &'static str {
    match value {
        Display::None => "none",
        Display::Block => "block",
        Display::Inline => "inline",
        Display::InlineBlock => "inline-block",
        Display::Flex => "flex",
        Display::InlineFlex => "inline-flex",
        Display::Grid => "grid",
        Display::InlineGrid => "inline-grid",
        Display::FlowRoot => "flow-root",
        Display::ListItem => "list-item",
        Display::Contents => "contents",
        Display::Table => "table",
        Display::InlineTable => "inline-table",
        Display::TableRowGroup => "table-row-group",
        Display::TableHeaderGroup => "table-header-group",
        Display::TableFooterGroup => "table-footer-group",
        Display::TableRow => "table-row",
        Display::TableCell => "table-cell",
        Display::TableColumnGroup => "table-column-group",
        Display::TableColumn => "table-column",
        Display::TableCaption => "table-caption",
    }
}

const fn position(value: Position) -> &'static str {
    match value {
        Position::Static => "static",
        Position::Relative => "relative",
        Position::Absolute => "absolute",
        Position::Fixed => "fixed",
        Position::Sticky => "sticky",
    }
}

const fn float(value: Float) -> &'static str {
    match value {
        Float::None => "none",
        Float::Left => "left",
        Float::Right => "right",
        Float::InlineStart => "inline-start",
        Float::InlineEnd => "inline-end",
    }
}

const fn clear(value: Clear) -> &'static str {
    match value {
        Clear::None => "none",
        Clear::Left => "left",
        Clear::Right => "right",
        Clear::Both => "both",
        Clear::InlineStart => "inline-start",
        Clear::InlineEnd => "inline-end",
    }
}

const fn overflow(value: Overflow) -> &'static str {
    match value {
        Overflow::Visible => "visible",
        Overflow::Hidden => "hidden",
        Overflow::Clip => "clip",
        Overflow::Scroll => "scroll",
        Overflow::Auto => "auto",
    }
}

const fn border_style(value: BorderStyle) -> &'static str {
    match value {
        BorderStyle::None => "none",
        BorderStyle::Hidden => "hidden",
        BorderStyle::Dotted => "dotted",
        BorderStyle::Dashed => "dashed",
        BorderStyle::Solid => "solid",
        BorderStyle::Double => "double",
        BorderStyle::Groove => "groove",
        BorderStyle::Ridge => "ridge",
        BorderStyle::Inset => "inset",
        BorderStyle::Outset => "outset",
    }
}

const fn text_align(value: TextAlign) -> &'static str {
    match value {
        TextAlign::Left => "left",
        TextAlign::Right => "right",
        TextAlign::Center => "center",
        TextAlign::Justify => "justify",
        TextAlign::Start => "start",
        TextAlign::End => "end",
        TextAlign::LegacyLeft => "-webkit-left",
        TextAlign::LegacyRight => "-webkit-right",
        TextAlign::LegacyCenter => "-webkit-center",
    }
}

const fn list_style_type(value: ListStyleType) -> &'static str {
    match value {
        ListStyleType::None => "none",
        ListStyleType::Disc => "disc",
        ListStyleType::Circle => "circle",
        ListStyleType::Square => "square",
        ListStyleType::Decimal => "decimal",
        ListStyleType::LowerAlpha => "lower-alpha",
        ListStyleType::UpperAlpha => "upper-alpha",
        ListStyleType::LowerRoman => "lower-roman",
        ListStyleType::UpperRoman => "upper-roman",
    }
}

const fn flex_direction(value: FlexDirection) -> &'static str {
    match value {
        FlexDirection::Row => "row",
        FlexDirection::RowReverse => "row-reverse",
        FlexDirection::Column => "column",
        FlexDirection::ColumnReverse => "column-reverse",
    }
}

const fn justify_content(value: JustifyContent) -> &'static str {
    match value {
        JustifyContent::FlexStart => "flex-start",
        JustifyContent::FlexEnd => "flex-end",
        JustifyContent::Center => "center",
        JustifyContent::SpaceBetween => "space-between",
        JustifyContent::SpaceAround => "space-around",
        JustifyContent::SpaceEvenly => "space-evenly",
        JustifyContent::Start => "start",
        JustifyContent::End => "end",
        JustifyContent::Left => "left",
        JustifyContent::Right => "right",
        JustifyContent::Stretch => "stretch",
    }
}

const fn align_items(value: AlignItems) -> &'static str {
    match value {
        AlignItems::Stretch => "stretch",
        AlignItems::FlexStart => "flex-start",
        AlignItems::FlexEnd => "flex-end",
        AlignItems::Center => "center",
        AlignItems::Baseline => "baseline",
        AlignItems::Start => "start",
        AlignItems::End => "end",
    }
}

const fn align_self(value: AlignSelf) -> &'static str {
    match value {
        AlignSelf::Auto => "auto",
        AlignSelf::Stretch => "stretch",
        AlignSelf::FlexStart => "flex-start",
        AlignSelf::FlexEnd => "flex-end",
        AlignSelf::Center => "center",
        AlignSelf::Baseline => "baseline",
        AlignSelf::Start => "start",
        AlignSelf::End => "end",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_property_has_a_value() {
        let style = ComputedStyle::initial();
        assert!(COMPUTED_PROPERTIES.is_sorted());
        for property in COMPUTED_PROPERTIES {
            let value = style.css_value(property, None);
            assert!(value.is_some_and(|value| !value.is_empty()), "{property}");
        }
        assert_eq!(style.css_value("nothing", None), None);
        assert_eq!(style.css_value("--nothing", None), None);
    }

    #[test]
    fn values_have_the_form_that_browsers_use() {
        let mut style = ComputedStyle::initial();
        style.color = Color::rgba(1, 2, 3, 128);
        style.background_color = Color::WHITE;
        style.font_family = vec!["Open Sans".into(), "serif".into()];
        style.line_height = LineHeight::Number(1.5);
        style.width = Size::Percent(50.0);
        style.margin_left = MarginValue::Auto;
        style.opacity = 0.1;
        style.transform = Some(vec![[MarginValue::Percent(-50.0), MarginValue::Px(-0.0)]]);
        style.z_index = Some(-1);
        let used = UsedSizes {
            has_size: true,
            content: [100.0, 20.5],
            border_box: [110.0, 30.5],
            margin: [0.0, 0.0, 0.0, 7.25],
            padding: [5.0; 4],
        };
        for (property, without_box, with_box) in [
            ("color", "rgba(1, 2, 3, 0.5)", "rgba(1, 2, 3, 0.5)"),
            (
                "background-color",
                "rgb(255, 255, 255)",
                "rgb(255, 255, 255)",
            ),
            (
                "font-family",
                "\"Open Sans\", serif",
                "\"Open Sans\", serif",
            ),
            ("line-height", "24px", "24px"),
            ("opacity", "0.1", "0.1"),
            ("z-index", "-1", "-1"),
            ("width", "50%", "100px"),
            ("height", "auto", "20.5px"),
            ("margin", "0px 0px 0px auto", "0px 0px 0px 7.25px"),
            ("padding", "0px", "5px"),
            (
                "transform",
                "matrix(1, 0, 0, 1, 0, 0)",
                "matrix(1, 0, 0, 1, -55, 0)",
            ),
            ("overflow", "visible", "visible"),
            ("flex", "0 1 auto", "0 1 auto"),
            ("transition-duration", "0s", "0s"),
        ] {
            let value = |used| style.css_value(property, used).unwrap();
            assert_eq!(value(None), without_box, "{property}");
            assert_eq!(value(Some(&used)), with_box, "{property}");
        }
        style.box_sizing = BoxSizing::BorderBox;
        assert_eq!(style.css_value("width", Some(&used)).unwrap(), "110px");
    }
}
