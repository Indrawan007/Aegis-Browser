//! Flow-relative properties such as `margin-inline-start`, which stand for a
//! physical one that depends on the direction of the text.

use aegis_css::ComponentValue;
use aegis_css::parser::trim_whitespace;

use crate::parse::whitespace_parts;

/// The physical declarations that a flow-relative one stands for, or `None` if
/// `name` is not flow-relative or its value has the wrong number of parts.
pub(crate) fn physical_declarations(
    name: &str,
    values: &[ComponentValue],
    rtl: bool,
) -> Option<Vec<(String, Vec<ComponentValue>)>> {
    // The first part of the name of a corner belongs to the lines of text.
    if let Some(corner) = name.strip_prefix("border-") {
        let (vertical, start) = match corner {
            "start-start-radius" => ("top", true),
            "start-end-radius" => ("top", false),
            "end-start-radius" => ("bottom", true),
            "end-end-radius" => ("bottom", false),
            _ => ("", true),
        };
        if !vertical.is_empty() {
            let side = if start == rtl { "right" } else { "left" };
            let name = format!("border-{vertical}-{side}-radius");
            return Some(vec![(name, values.to_vec())]);
        }
    }
    let (base, rest) = ["margin", "padding", "border", "inset"]
        .into_iter()
        .find_map(|base| Some((base, name.strip_prefix(base)?.strip_prefix('-')?)))?;
    let (start, end, rest) = if let Some(rest) = rest.strip_prefix("inline") {
        let (start, end) = if rtl {
            ("right", "left")
        } else {
            ("left", "right")
        };
        (start, end, rest)
    } else {
        ("top", "bottom", rest.strip_prefix("block")?)
    };
    let (sides, suffix) = if let Some(suffix) = rest.strip_prefix("-start") {
        (vec![start], suffix)
    } else if let Some(suffix) = rest.strip_prefix("-end") {
        (vec![end], suffix)
    } else {
        (vec![start, end], rest)
    };
    if !(suffix.is_empty() || base == "border" && matches!(suffix, "-width" | "-style" | "-color"))
    {
        return None;
    }

    // `border-inline` gives both sides the same border. Other properties for
    // two sides take a value for each.
    let is_whole = sides.len() == 1 || base == "border" && suffix.is_empty();
    let parts = if is_whole {
        vec![values]
    } else {
        whitespace_parts(trim_whitespace(values))
    };
    if parts.is_empty() || parts.len() > 2 {
        return None;
    }
    let declarations = sides.iter().enumerate().map(|(index, side)| {
        let name = if base == "inset" {
            (*side).to_owned()
        } else {
            format!("{base}-{side}{suffix}")
        };
        (name, parts[index.min(parts.len() - 1)].to_vec())
    });
    Some(declarations.collect())
}
