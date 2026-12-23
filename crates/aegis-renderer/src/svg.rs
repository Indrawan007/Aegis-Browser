//! SVG drawings, from files and from `<svg>` elements in a page.
//!
//! Drawings never load anything: references to files, addresses, and embedded
//! images are ignored, and text is not drawn. Scripts in them do not run here.

use aegis_compositor::ImageBitmap;
use aegis_core::Size;
use aegis_dom::{Document, NodeId, NodeKind};
use aegis_style::{ComputedStyle, Display, StyledDocument};
use resvg::usvg::{ImageHrefResolver, Options, Resolvers, Tree};
use resvg::{tiny_skia, usvg};

use crate::ImageError;

/// Longest source of a single drawing in bytes.
const MAX_SOURCE_BYTES: usize = 2 * 1024 * 1024;
/// Deepest nesting of elements in a drawing. Parsing and drawing are recursive.
const MAX_DEPTH: u32 = 128;
/// Largest side of a rasterized drawing.
const MAX_SIDE: u32 = 8192;

/// A parsed SVG file. It is turned into pixels at the size it is shown at.
pub struct SvgImage {
    tree: Tree,
}

impl std::fmt::Debug for SvgImage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SvgImage")
            .field("size", &self.size())
            .finish_non_exhaustive()
    }
}

impl SvgImage {
    /// Parse an uncompressed SVG file.
    pub fn parse(source: &[u8]) -> Result<Self, ImageError> {
        if source.len() > MAX_SOURCE_BYTES {
            return Err(ImageError::InvalidSvg("the source is too long".to_owned()));
        }
        let options = Options {
            max_depth: MAX_DEPTH,
            ..Options::default()
        };
        // The default resolver would read local files.
        let resolvers = Resolvers {
            image_href: ImageHrefResolver {
                resolve_data: Box::new(|_, _, _, _| None),
                resolve_string: Box::new(|_, _, _| None),
            },
        };
        let tree = Tree::from_data(source, &options, &resolvers)
            .map_err(|error: usvg::Error| ImageError::InvalidSvg(error.to_string()))?;
        Ok(Self { tree })
    }

    /// Natural size in CSS pixels.
    #[must_use]
    pub fn size(&self) -> Size {
        let size = self.tree.size();
        Size {
            width: size.width(),
            height: size.height(),
        }
    }

    /// Draw the image centered in a bitmap, as large as fits without distortion.
    /// Returns `None` if a side is zero or too long.
    #[must_use]
    pub fn rasterize(&self, width: u32, height: u32) -> Option<ImageBitmap> {
        if width > MAX_SIDE || height > MAX_SIDE {
            return None;
        }
        let mut pixels = tiny_skia::Pixmap::new(width, height)?;
        let size = self.tree.size();
        let (box_width, box_height) = (width as f32, height as f32);
        let scale = (box_width / size.width()).min(box_height / size.height());
        let transform = tiny_skia::Transform::from_row(
            scale,
            0.0,
            0.0,
            scale,
            (box_width - size.width() * scale) / 2.0,
            (box_height - size.height() * scale) / 2.0,
        );
        resvg::render(&self.tree, transform, &mut pixels.as_mut());
        ImageBitmap::from_rgba8(width, height, &pixels.take_demultiplied())
    }
}

/// Whether a file that is not a known bitmap could be an SVG image.
pub(crate) fn looks_like_svg(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    bytes.trim_ascii_start().starts_with(b"<") && bytes.windows(4).any(|window| window == b"<svg")
}

/// The source of an `<svg>` element as a file of its own that is `width` by
/// `height` pixels large. Returns `None` if it is too long.
///
/// HTML lowercases names, but in SVG their case matters, so it is restored.
/// Hidden elements are left out. Other styles from the page have no effect
/// except for `color`, which `currentColor` refers to.
pub(crate) fn element_source(
    document: &Document,
    styles: &StyledDocument,
    element: NodeId,
    width: u32,
    height: u32,
) -> Option<String> {
    let mut out = String::from(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\"",
    );
    push_attribute(&mut out, "width", &width.to_string());
    push_attribute(&mut out, "height", &height.to_string());
    let attributes = document.attributes(element).ok()?;
    if document.attribute(element, "color").ok()?.is_none() {
        let color = styles.get(element)?.color;
        let alpha = f32::from(color.a) / 255.0;
        let color = format!("rgba({}, {}, {}, {alpha})", color.r, color.g, color.b);
        push_attribute(&mut out, "color", &color);
    }
    for attribute in attributes {
        match attribute.name.as_str() {
            "width" | "height" => {}
            // The page already applies the opacity to the whole element.
            "style" => {
                let style = format!("{};opacity:1", attribute.value);
                push_attribute(&mut out, "style", &style);
            }
            name => push_attribute(&mut out, name, &attribute.value),
        }
    }
    out.push('>');

    let mut open = vec![("svg", document.node(element).ok()?.children().iter())];
    while let Some((name, children)) = open.last_mut() {
        if out.len() > MAX_SOURCE_BYTES {
            return None;
        }
        let Some(&child) = children.next() else {
            out.push_str("</");
            out.push_str(name);
            out.push('>');
            open.pop();
            continue;
        };
        let node = document.node(child).ok()?;
        match node.kind() {
            NodeKind::Text(text) => push_escaped(&mut out, text),
            NodeKind::Element(data) => {
                let name = data.name();
                let hidden = styles.get(child).is_some_and(is_hidden) && name != "style";
                if hidden || !is_xml_name(name) || matches!(name, "script" | "foreignobject") {
                    continue;
                }
                let name = restore_case(name, CAMEL_CASE_ELEMENTS);
                out.push('<');
                out.push_str(name);
                for attribute in data.attributes() {
                    push_attribute(&mut out, &attribute.name, &attribute.value);
                }
                out.push('>');
                open.push((name, node.children().iter()));
            }
            _ => {}
        }
    }
    Some(out)
}

fn is_hidden(style: &ComputedStyle) -> bool {
    style.display == Display::None
}

fn push_attribute(out: &mut String, name: &str, value: &str) {
    let is_known_prefix = matches!(name, "xlink:href" | "xml:space");
    if name == "xmlns" || !(is_known_prefix || is_xml_name(name)) {
        return;
    }
    out.push(' ');
    out.push_str(restore_case(name, CAMEL_CASE_ATTRIBUTES));
    out.push_str("=\"");
    push_escaped(out, value);
    out.push('"');
}

fn push_escaped(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(ch),
            // Not allowed in XML in any form.
            '\0'..='\x1f' | '\u{fffe}' | '\u{ffff}' => {}
            _ => out.push(ch),
        }
    }
}

/// Whether a name is valid in XML without declaring a prefix.
fn is_xml_name(name: &str) -> bool {
    name.starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '_')
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
}

fn restore_case<'a>(name: &'a str, known: &[&'static str]) -> &'a str {
    known
        .iter()
        .find(|known| known.eq_ignore_ascii_case(name))
        .copied()
        .unwrap_or(name)
}

const CAMEL_CASE_ELEMENTS: &[&str] = &[
    "clipPath",
    "feBlend",
    "feColorMatrix",
    "feComponentTransfer",
    "feComposite",
    "feConvolveMatrix",
    "feDiffuseLighting",
    "feDisplacementMap",
    "feDistantLight",
    "feDropShadow",
    "feFlood",
    "feFuncA",
    "feFuncB",
    "feFuncG",
    "feFuncR",
    "feGaussianBlur",
    "feImage",
    "feMerge",
    "feMergeNode",
    "feMorphology",
    "feOffset",
    "fePointLight",
    "feSpecularLighting",
    "feSpotLight",
    "feTile",
    "feTurbulence",
    "linearGradient",
    "radialGradient",
    "textPath",
];

const CAMEL_CASE_ATTRIBUTES: &[&str] = &[
    "baseFrequency",
    "clipPathUnits",
    "diffuseConstant",
    "edgeMode",
    "filterUnits",
    "gradientTransform",
    "gradientUnits",
    "kernelMatrix",
    "kernelUnitLength",
    "lengthAdjust",
    "limitingConeAngle",
    "markerHeight",
    "markerUnits",
    "markerWidth",
    "maskContentUnits",
    "maskUnits",
    "numOctaves",
    "pathLength",
    "patternContentUnits",
    "patternTransform",
    "patternUnits",
    "pointsAtX",
    "pointsAtY",
    "pointsAtZ",
    "preserveAlpha",
    "preserveAspectRatio",
    "primitiveUnits",
    "refX",
    "refY",
    "specularConstant",
    "specularExponent",
    "spreadMethod",
    "startOffset",
    "stdDeviation",
    "stitchTiles",
    "surfaceScale",
    "systemLanguage",
    "tableValues",
    "targetX",
    "targetY",
    "textLength",
    "viewBox",
    "xChannelSelector",
    "yChannelSelector",
];
