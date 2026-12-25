//! Style engine: stylesheet matching, cascade, inheritance, CSS variables, and
//! computed style resolution.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use aegis_css::parser::trim_whitespace;
use aegis_css::{
    BlockKind, Color, ComponentValue, Declaration, LengthContext, LengthPercentage, MediaContext,
    Specificity, Stylesheet, Token, parse_component_values, parse_declarations,
};
use aegis_dom::{Document, NodeId, NodeKind};

use crate::StyleError;
use crate::computed::{
    BorderSpacing, Clear, ComputedStyle, Direction, Display, FlexBasis, Float, GridTemplate,
    LineHeight, MarginValue, Overflow, PaddingValue, Position, PseudoKind, Size, TextAlign,
    TrackSize,
};
use crate::logical::physical_declarations;
use crate::matching::{matches_pseudo_element, matches_selector, pseudo_target};
use crate::parse::{
    ALL_LONGHANDS, CssWideKeyword, FontSizeKeyword, Longhand, SpecifiedBorderWidth, SpecifiedColor,
    SpecifiedFlexBasis, SpecifiedFontSize, SpecifiedFontWeight, SpecifiedGridTemplate,
    SpecifiedLineHeight, SpecifiedMargin, SpecifiedSize, SpecifiedTrackSize, SpecifiedValue,
    parse_declaration_value, shorthand_longhands_for,
};
use crate::rules::{IndexedDeclaration, RuleIndex, longhand_values};

const MAX_VAR_DEPTH: usize = 32;

const USER_AGENT_CSS: &str = r#"
html, body, div, p, h1, h2, h3, h4, h5, h6, ul, ol, dl, dt, dd, li, section,
article, header, footer, nav, main, aside, figure, figcaption, blockquote, pre,
form, fieldset, address, hr, center, details, summary, dialog {
    display: block;
}
details:not([open]) > :not(summary), dialog:not([open]) { display: none; }
head, style, script, meta, link, title, base, template, [hidden] { display: none; }
li { display: list-item; }
table { display: table; box-sizing: border-box; border-spacing: 2px; border-collapse: separate; }
thead { display: table-header-group; }
tbody { display: table-row-group; }
tfoot { display: table-footer-group; }
tr { display: table-row; }
td, th { display: table-cell; }
caption { display: table-caption; }
colgroup { display: table-column-group; }
col { display: table-column; }
thead, tbody, tfoot { vertical-align: middle; }
tr, td, th { vertical-align: inherit; }
td, th { padding: 1px; }
th { font-weight: bold; text-align: center; }
caption { text-align: center; }
center { text-align: -webkit-center; }
body { margin: 8px; }
p, dl, ul, ol, pre { margin-top: 1em; margin-bottom: 1em; }
blockquote, figure { margin: 1em 40px; }
ul, ol { padding-inline-start: 40px; }
ul { list-style-type: disc; }
ol { list-style-type: decimal; }
ul ul, ol ul { list-style-type: circle; }
ul ul ul, ul ol ul, ol ul ul, ol ol ul { list-style-type: square; }
ul ul, ul ol, ol ul, ol ol { margin-top: 0; margin-bottom: 0; }
dd { margin-inline-start: 40px; }
bdi, [dir] { unicode-bidi: isolate; }
bdo, bdo[dir] { unicode-bidi: isolate-override; }
hr { margin: 0.5em auto; border: 1px inset #808080; }
strong, b { font-weight: bold; }
em, i, cite, dfn { font-style: italic; }
h1 { font-size: 2em; font-weight: bold; margin: 0.67em 0; }
h2 { font-size: 1.5em; font-weight: bold; margin: 0.83em 0; }
h3 { font-size: 1.17em; font-weight: bold; margin: 1em 0; }
h4 { font-weight: bold; margin: 1.33em 0; }
h5 { font-size: 0.83em; font-weight: bold; margin: 1.67em 0; }
h6 { font-size: 0.67em; font-weight: bold; margin: 2.33em 0; }
pre, code, kbd, samp { font-family: monospace; }
pre { white-space: pre; }
pre[wrap] { white-space: pre-wrap; }
nobr { white-space: nowrap; }
small { font-size: smaller; }
big { font-size: larger; }
a:any-link { color: #0000ee; text-decoration: underline; }
u, ins { text-decoration: underline; }
input, textarea, select, button {
    display: inline-block;
    font: 13.3333px sans-serif;
    color: #000000;
    text-align: start;
}
input, textarea { padding: 1px 2px; border: 1px solid #767676; background-color: #ffffff; }
input { white-space: pre; }
textarea { font-family: monospace; white-space: pre-wrap; }
select {
    box-sizing: border-box;
    padding: 1px 4px;
    border: 1px solid #767676;
    background-color: #ffffff;
    white-space: pre;
}
button, input[type="submit" i], input[type="reset" i], input[type="button" i],
input[type="image" i], input[type="file" i] {
    box-sizing: border-box;
    padding: 1px 6px;
    border: 1px solid #767676;
    background-color: #efefef;
    text-align: center;
}
button { white-space: normal; }
input[type="checkbox" i], input[type="radio" i] {
    box-sizing: border-box;
    margin: 3px 3px 3px 4px;
    padding: 0;
    border: 0;
    background-color: transparent;
}
input[type="search" i] { box-sizing: border-box; }
input[type="hidden" i], datalist { display: none; }
input:disabled, textarea:disabled, select:disabled, button:disabled {
    border-color: #c5c5c5;
    color: #6d6d6d;
}
fieldset { margin: 0 2px; padding: 0.35em 0.75em 0.625em; border: 2px groove #c0c0c0; }
optgroup { font-weight: bold; }
option, optgroup { display: block; }
s, strike, del { text-decoration: line-through; }
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    UserAgent,
    User,
    Author,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Priority {
    rank: u8,
    specificity: Specificity,
    order: u32,
}

struct MatchedDeclaration<'a> {
    priority: Priority,
    declaration: Cow<'a, Declaration>,
    /// `None` if it belongs to the element itself.
    indexed: Option<&'a IndexedDeclaration<'a>>,
}

/// An author stylesheet with its address, if it differs from the document.
#[derive(Clone, Debug)]
struct AuthorSheet {
    stylesheet: Stylesheet,
    base: Option<Arc<str>>,
}

/// Declarations for an element and for its pseudo-elements.
#[derive(Default)]
struct MatchedDeclarations<'a> {
    element: Vec<MatchedDeclaration<'a>>,
    before: Vec<MatchedDeclaration<'a>>,
    after: Vec<MatchedDeclaration<'a>>,
    /// Number of declarations so far.
    count: u32,
}

impl<'a> MatchedDeclarations<'a> {
    fn next_order(&mut self) -> u32 {
        let order = self.count;
        self.count = order.wrapping_add(1);
        order
    }

    /// Add declarations of the element itself, which come after those before.
    fn add_own(&mut self, declarations: Vec<Declaration>, is_inline: bool) {
        for declaration in declarations {
            let priority = Priority {
                rank: cascade_rank(Origin::Author, declaration.important, is_inline),
                specificity: Specificity::default(),
                order: self.next_order(),
            };
            self.element.push(MatchedDeclaration {
                priority,
                declaration: Cow::Owned(declaration),
                indexed: None,
            });
        }
    }
}

fn collect_declarations<'a>(
    rules: &'a RuleIndex<'a>,
    document: &Document,
    element: NodeId,
) -> Result<MatchedDeclarations<'a>, StyleError> {
    let mut matched = MatchedDeclarations::default();
    // Presentational attributes rank as author rules that precede every author
    // stylesheet and have no specificity.
    let mut hints = Some(presentational_hints(document, element)?);
    for (rule, selectors) in rules.candidates(document, element)? {
        if rule.origin == Origin::Author
            && let Some(hints) = hints.take()
        {
            matched.add_own(hints, false);
        }
        // 0 is the element itself, 1 its `::before`, and 2 its `::after`.
        let mut specificity: [Option<Specificity>; 3] = [None; 3];
        for selector in selectors {
            let target = match pseudo_target(selector) {
                Some(PseudoKind::Before) => 1,
                Some(PseudoKind::After) => 2,
                None if selector.has_pseudo_element() => continue,
                None => 0,
            };
            let matches = if target == 0 {
                matches_selector(document, element, selector, None)?
            } else {
                matches_pseudo_element(document, element, selector, PseudoKind::ALL[target - 1])?
            };
            if matches {
                let best = &mut specificity[target];
                *best = (*best).max(Some(selector.specificity));
            }
        }
        for (target, specificity) in specificity.into_iter().enumerate() {
            let Some(specificity) = specificity else {
                continue;
            };
            for indexed in &rule.declarations {
                let declaration = indexed.declaration;
                let priority = Priority {
                    rank: cascade_rank(rule.origin, declaration.important, false),
                    specificity,
                    order: matched.next_order(),
                };
                let list = match target {
                    1 => &mut matched.before,
                    2 => &mut matched.after,
                    _ => &mut matched.element,
                };
                list.push(MatchedDeclaration {
                    priority,
                    declaration: Cow::Borrowed(declaration),
                    indexed: Some(indexed),
                });
            }
        }
    }
    matched.add_own(hints.unwrap_or_default(), false);
    if let Some(inline) = document.attribute(element, "style")? {
        matched.add_own(parse_declarations(inline), true);
    }
    matched.element.sort_by_key(|item| item.priority);
    matched.before.sort_by_key(|item| item.priority);
    matched.after.sort_by_key(|item| item.priority);
    Ok(matched)
}

/// The value of `clear` if the `::after` pseudo-element is a block, from its
/// declarations in ascending priority order.
fn clear_after(after: &[MatchedDeclaration<'_>]) -> Clear {
    let mut has_content = false;
    let mut display = Display::Inline;
    let mut clear = Clear::None;
    let mut in_flow = [true; 2];
    for MatchedDeclaration { declaration, .. } in after {
        if declaration.name == "content" {
            let keyword = match trim_whitespace(&declaration.value) {
                [value] => value.as_ident().map(str::to_ascii_lowercase),
                _ => None,
            };
            has_content = !matches!(keyword.as_deref(), Some("none" | "normal"));
            continue;
        }
        let entries = parse_declaration_value(&declaration.name, &declaration.value);
        for (_, value) in entries.into_iter().flatten() {
            match value {
                SpecifiedValue::Display(value) => display = value,
                SpecifiedValue::Clear(value) => clear = value,
                SpecifiedValue::Float(value) => in_flow[0] = value == Float::None,
                SpecifiedValue::Position(value) => {
                    in_flow[1] = !matches!(value, Position::Absolute | Position::Fixed);
                }
                _ => {}
            }
        }
    }
    let is_block = matches!(
        display,
        Display::Block
            | Display::FlowRoot
            | Display::ListItem
            | Display::Flex
            | Display::Grid
            | Display::Table
    );
    if has_content && is_block && in_flow == [true; 2] {
        clear
    } else {
        Clear::None
    }
}

fn cascade_rank(origin: Origin, important: bool, inline: bool) -> u8 {
    match (origin, important, inline) {
        (Origin::UserAgent, false, _) => 0,
        (Origin::User, false, _) => 1,
        (Origin::Author, false, false) => 2,
        (Origin::Author, false, true) => 3,
        (Origin::Author, true, false) => 4,
        (Origin::Author, true, true) => 5,
        (Origin::User, true, _) => 6,
        (Origin::UserAgent, true, _) => 7,
    }
}

/// Computed styles for every element in a document.
#[derive(Clone, Debug, Default)]
pub struct StyledDocument {
    styles: HashMap<NodeId, ComputedStyle>,
    /// Styles of the generated `::before` and `::after` boxes, only for
    /// elements that have one.
    pseudos: HashMap<(NodeId, PseudoKind), ComputedStyle>,
}

impl StyledDocument {
    #[must_use]
    pub fn get(&self, node: NodeId) -> Option<&ComputedStyle> {
        self.styles.get(&node)
    }

    /// The style of the generated box of an element, if it has one: its
    /// `::before` or `::after` pseudo-element.
    #[must_use]
    pub fn pseudo_style(&self, node: NodeId, kind: PseudoKind) -> Option<&ComputedStyle> {
        self.pseudos.get(&(node, kind))
    }

    #[must_use]
    pub fn contains(&self, node: NodeId) -> bool {
        self.styles.contains_key(&node)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.styles.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.styles.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (NodeId, &ComputedStyle)> {
        self.styles.iter().map(|(&node, style)| (node, style))
    }
}

/// Style engine holding the UA, user, and author stylesheets plus media state.
#[derive(Clone, Debug)]
pub struct StyleEngine {
    user_agent: Stylesheet,
    user_sheets: Vec<Stylesheet>,
    author_sheets: Vec<AuthorSheet>,
    media: MediaContext,
}

impl Default for StyleEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl StyleEngine {
    /// Create an engine with the built-in minimal user-agent stylesheet and
    /// default media context (1024x768 screen, light color scheme).
    #[must_use]
    pub fn new() -> Self {
        Self {
            user_agent: Stylesheet::parse(USER_AGENT_CSS),
            user_sheets: Vec::new(),
            author_sheets: Vec::new(),
            media: MediaContext::default(),
        }
    }

    #[must_use]
    pub fn with_media(media: MediaContext) -> Self {
        let mut engine = Self::new();
        engine.media = media;
        engine
    }

    #[must_use]
    pub fn media(&self) -> &MediaContext {
        &self.media
    }

    pub fn set_media(&mut self, media: MediaContext) {
        self.media = media;
    }

    #[must_use]
    pub fn user_agent_stylesheet(&self) -> &Stylesheet {
        &self.user_agent
    }

    pub fn add_user_stylesheet(&mut self, stylesheet: Stylesheet) {
        self.user_sheets.push(stylesheet);
    }

    pub fn add_author_stylesheet(&mut self, stylesheet: Stylesheet) {
        self.author_sheets.push(AuthorSheet {
            stylesheet,
            base: None,
        });
    }

    pub fn add_user_css(&mut self, css: &str) {
        self.user_sheets.push(Stylesheet::parse(css));
    }

    pub fn add_author_css(&mut self, css: &str) {
        self.add_author_stylesheet(Stylesheet::parse(css));
    }

    /// Add a stylesheet that was loaded from an address of its own, which its
    /// relative addresses refer to.
    pub fn add_author_css_from(&mut self, css: &str, address: &str) {
        self.author_sheets.push(AuthorSheet {
            stylesheet: Stylesheet::parse(css),
            base: Some(address.into()),
        });
    }

    pub fn clear_author_stylesheets(&mut self) {
        self.author_sheets.clear();
    }

    /// Compute the style of a single element, resolving ancestors as needed.
    pub fn compute_style(
        &self,
        document: &Document,
        element: NodeId,
    ) -> Result<ComputedStyle, StyleError> {
        let node = document.node(element)?;
        if !node.is_element() {
            return Err(StyleError::NotElement(element));
        }
        // Walk ancestors from the topmost element down to `element`.
        let mut chain = Vec::new();
        let mut current = Some(element);
        while let Some(id) = current {
            chain.push(id);
            let node = document.node(id)?;
            current = node
                .parent()
                .filter(|&parent| document.node(parent).is_ok_and(|node| node.is_element()));
        }
        chain.reverse();
        let rules = self.index();
        let mut parent_style: Option<ComputedStyle> = None;
        let mut root_font: Option<f32> = None;
        for id in chain {
            let (style, root, _) =
                self.compute_element_style(&rules, document, id, parent_style.as_ref(), root_font)?;
            root_font = Some(root);
            parent_style = Some(style);
        }
        parent_style.ok_or(StyleError::NotElement(element))
    }

    /// Compute styles for all elements connected to the document root.
    pub fn compute_styles(&self, document: &Document) -> Result<StyledDocument, StyleError> {
        let mut styled = StyledDocument::default();
        let rules = self.index();
        let root = document.root();
        let children: Vec<NodeId> = document.node(root)?.children().to_vec();
        for child in children {
            if document.node(child)?.is_element() {
                self.compute_subtree(&rules, document, child, None, None, &mut styled)?;
            }
        }
        move_overflow_to_viewport(document, &mut styled);
        Ok(styled)
    }

    fn compute_subtree(
        &self,
        rules: &RuleIndex<'_>,
        document: &Document,
        element: NodeId,
        parent_style: Option<&ComputedStyle>,
        root_font: Option<f32>,
        styled: &mut StyledDocument,
    ) -> Result<(), StyleError> {
        let (style, root, pseudos) =
            self.compute_element_style(rules, document, element, parent_style, root_font)?;
        for &child in document.node(element)?.children() {
            if document.node(child)?.is_element() {
                self.compute_subtree(rules, document, child, Some(&style), Some(root), styled)?;
            }
        }
        for (kind, pseudo) in pseudos {
            styled.pseudos.insert((element, kind), pseudo);
        }
        styled.styles.insert(element, style);
        Ok(())
    }

    /// All rules for the current medium.
    fn index(&self) -> RuleIndex<'_> {
        let mut index = RuleIndex::default();
        index.add(&self.user_agent, Origin::UserAgent, None, &self.media);
        for sheet in &self.user_sheets {
            index.add(sheet, Origin::User, None, &self.media);
        }
        for sheet in &self.author_sheets {
            let base = sheet.base.as_ref();
            index.add(&sheet.stylesheet, Origin::Author, base, &self.media);
        }
        index
    }

    #[allow(clippy::type_complexity)]
    fn compute_element_style(
        &self,
        rules: &RuleIndex<'_>,
        document: &Document,
        element: NodeId,
        parent: Option<&ComputedStyle>,
        parent_root_font: Option<f32>,
    ) -> Result<(ComputedStyle, f32, Vec<(PseudoKind, ComputedStyle)>), StyleError> {
        let matched = collect_declarations(rules, document, element)?;
        let (mut style, root_font_size) =
            self.build_style(&matched.element, parent, parent_root_font, element);
        style.clear_after = clear_after(&matched.after);
        // A pseudo-element inherits from the element it belongs to and gets a
        // box only if it has content to show.
        let mut pseudos = Vec::new();
        for kind in PseudoKind::ALL {
            let declarations = match kind {
                PseudoKind::Before => &matched.before,
                PseudoKind::After => &matched.after,
            };
            if declarations.is_empty() {
                continue;
            }
            let (pseudo, _) =
                self.build_style(declarations, Some(&style), Some(root_font_size), element);
            if pseudo.content.is_some() && pseudo.display != Display::None {
                pseudos.push((kind, pseudo));
            }
        }
        Ok((style, root_font_size, pseudos))
    }

    /// One computed style, for an element or for one of its pseudo-elements.
    /// `parent` is what inherited values come from.
    fn build_style(
        &self,
        matched: &[MatchedDeclaration<'_>],
        parent: Option<&ComputedStyle>,
        parent_root_font: Option<f32>,
        element: NodeId,
    ) -> (ComputedStyle, f32) {
        // Cascade custom properties first, then resolve var() references.
        let mut custom_winners: BTreeMap<&str, &[ComponentValue]> = BTreeMap::new();
        for item in matched {
            if item.declaration.name.starts_with("--") {
                custom_winners.insert(&item.declaration.name, &item.declaration.value);
            }
        }
        let custom_properties = resolve_custom_properties(parent, &custom_winners);
        // Flow-relative properties depend on the direction.
        let rtl = cascade_direction(matched, &custom_properties, parent).is_rtl();

        // Cascade standard longhands in ascending priority order.
        let mut winners: HashMap<Longhand, SpecifiedValue> = HashMap::new();
        for item in matched {
            let name = &item.declaration.name;
            if name.starts_with("--") {
                continue;
            }
            if let Some(values) = item.indexed.and_then(IndexedDeclaration::common_values) {
                winners.extend(values.iter().cloned());
                continue;
            }
            let base = item.indexed.and_then(|indexed| indexed.base);
            let contains_var = contains_var_function(&item.declaration.value);
            let values = substitute_vars(
                &item.declaration.value,
                &custom_properties,
                &mut Vec::new(),
                0,
            );
            // A value that cannot be computed counts as `unset`.
            let values = values.unwrap_or_else(|| parse_component_values("unset"));
            let mut apply =
                |name: &str, values: &[ComponentValue]| match longhand_values(name, values, base) {
                    Some(entries) => winners.extend(entries),
                    None if contains_var => apply_unset(name, &mut winners),
                    None => {}
                };
            match physical_declarations(name, &values, rtl) {
                Some(declarations) => {
                    for (name, values) in &declarations {
                        apply(name, values);
                    }
                }
                None => apply(name, &values),
            }
        }

        let mut style = ComputedStyle::initial();
        if let Some(parent) = parent {
            for &longhand in ALL_LONGHANDS {
                if longhand.is_inherited() {
                    copy_field(&mut style, parent, longhand);
                }
            }
        }
        let parent_font_size = parent.map_or(16.0, |style| style.font_size);
        let root_font_basis = parent_root_font.unwrap_or(16.0);
        style.font_size = resolve_font_size(
            winners.get(&Longhand::FontSize),
            parent,
            parent_font_size,
            root_font_basis,
            &self.media,
        );
        let root_font_size = if parent.is_none() {
            style.font_size
        } else {
            parent_root_font.unwrap_or(16.0)
        };
        let length_context = LengthContext {
            font_size: style.font_size,
            root_font_size,
            viewport_width: self.media.width,
            viewport_height: self.media.height,
        };

        for &longhand in ALL_LONGHANDS {
            if longhand == Longhand::FontSize {
                continue;
            }
            apply_longhand(
                &mut style,
                longhand,
                winners.get(&longhand),
                parent,
                &length_context,
            );
        }
        normalize_border_widths(&mut style);
        default_border_colors(&mut style, &winners);
        // Tables do not pass on the alignment of `<center>` and `align`.
        if matches!(style.display, Display::Table | Display::InlineTable)
            && style.text_align.is_legacy()
        {
            style.text_align = TextAlign::Start;
        }
        if matches!(style.position, Position::Absolute | Position::Fixed)
            || matches!(style.display, Display::Contents)
        {
            style.float = Float::None;
        } else if style.float != Float::None {
            style.display = style.display.blockified();
        }
        normalize_overflow(&mut style);
        style.custom_properties = custom_properties;
        propagate_text_decorations(&mut style, element, parent);

        (style, root_font_size)
    }
}

/// An element that clips or scrolls in one direction cannot let its content
/// overflow in the other one.
fn normalize_overflow(style: &mut ComputedStyle) {
    let is_open = |overflow| matches!(overflow, Overflow::Visible | Overflow::Clip);
    let (x, y) = (style.overflow_x, style.overflow_y);
    for (own, other) in [(&mut style.overflow_x, y), (&mut style.overflow_y, x)] {
        if *own == Overflow::Visible && !is_open(other) {
            *own = Overflow::Auto;
        }
    }
}

/// `overflow` of the root element and `<body>` is about the viewport, so the
/// elements themselves do not clip or scroll. Pages always scroll here, whatever
/// the value is: many are locked until a script finds that they are ready.
///
/// If both have a value, the one of `<body>` should apply to its box. That box
/// usually fills the viewport, and scrolling the page instead looks the same.
fn move_overflow_to_viewport(document: &Document, styled: &mut StyledDocument) {
    let Some(root) = document.document_element() else {
        return;
    };
    let body = document.node(root).ok().and_then(|root| {
        let mut children = root.children().iter().copied();
        children.find(|&child| document.tag_name(child).is_ok_and(|name| name == "body"))
    });
    for node in [Some(root), body].into_iter().flatten() {
        if let Some(style) = styled.styles.get_mut(&node) {
            style.overflow_x = Overflow::Visible;
            style.overflow_y = Overflow::Visible;
        }
    }
}

/// Attributes that HTML maps to CSS: image sizes and the presentation of tables,
/// lists, and aligned blocks.
fn presentational_hints(
    document: &Document,
    element: NodeId,
) -> Result<Vec<Declaration>, StyleError> {
    let tag = document.tag_name(element)?;
    let attribute = |name| document.attribute(element, name);
    let mut hints = Vec::new();
    let mut hint = |name: &str, value: &str| {
        hints.push(Declaration {
            name: name.to_owned(),
            value: parse_component_values(value),
            important: false,
        });
    };

    let sizes: &[&str] = match tag {
        "img" | "svg" | "table" | "td" | "th" => &["width", "height"],
        "col" | "colgroup" => &["width"],
        "tr" => &["height"],
        _ => &[],
    };
    for &name in sizes {
        let value = attribute(name)?.and_then(|value| match tag {
            "svg" => Some(parse_svg_length(value)),
            _ => parse_dimension_attribute(value),
        });
        if let Some(value) = value {
            hint(name, &value);
        }
    }

    let dir = attribute("dir")?.map(str::to_ascii_lowercase);
    match dir.as_deref() {
        Some(dir @ ("ltr" | "rtl")) => hint("direction", dir),
        Some("auto") => hint("direction", content_direction(document, element)?),
        _ if tag == "bdi" => hint("direction", content_direction(document, element)?),
        _ => {}
    }

    let is_cell = matches!(tag, "td" | "th");
    let is_table_part = is_cell || matches!(tag, "tr" | "thead" | "tbody" | "tfoot");
    if is_table_part || matches!(tag, "table" | "body") {
        if let Some(color) = attribute("bgcolor")?.and_then(parse_legacy_color) {
            hint("background-color", &color);
        }
        if let Some(address) = attribute("background")?.map(str::trim)
            && !address.is_empty()
        {
            let address = escape_string(address);
            hint("background-image", &format!("url(\"{address}\")"));
        }
    }
    if let Some(align) = attribute("align")? {
        let align = align.trim().to_ascii_lowercase();
        let keyword = match align.as_str() {
            "left" | "right" | "center" | "justify" => align.as_str(),
            "middle" => "center",
            _ => "",
        };
        if matches!(tag, "table" | "img") && matches!(keyword, "left" | "right") {
            hint("float", keyword);
        } else if tag == "table" {
            if keyword == "center" {
                hint("margin-left", "auto");
                hint("margin-right", "auto");
            }
        } else if is_table_part || tag == "div" {
            // These also align the blocks inside.
            if keyword == "justify" {
                hint("text-align", keyword);
            } else if !keyword.is_empty() {
                hint("text-align", &format!("-webkit-{keyword}"));
            }
        } else if matches!(tag, "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
            && !keyword.is_empty()
        {
            hint("text-align", keyword);
        }
    }
    if is_table_part {
        if let Some(align) = attribute("valign")? {
            let align = align.trim().to_ascii_lowercase();
            if matches!(align.as_str(), "top" | "middle" | "bottom" | "baseline") {
                hint("vertical-align", &align);
            }
        }
    }

    if tag == "br" {
        let clear = attribute("clear")?.map(|value| value.trim().to_ascii_lowercase());
        match clear.as_deref() {
            Some(side @ ("left" | "right")) => hint("clear", side),
            Some("all" | "both") => hint("clear", "both"),
            _ => {}
        }
    }

    if is_cell && attribute("nowrap")?.is_some() {
        hint("white-space", "nowrap");
    }

    if tag == "table" {
        if let Some(spacing) = attribute("cellspacing")?.and_then(parse_pixels_attribute) {
            hint("border-spacing", &format!("{spacing}px"));
        }
        let border = table_border(document, element)?;
        if border > 0.0 {
            hint("border", &format!("{border}px outset #808080"));
        }
    }
    if is_cell {
        let table = document.ancestors(element)?.find(|&ancestor| {
            document
                .tag_name(ancestor)
                .is_ok_and(|name| name == "table")
        });
        if let Some(table) = table {
            if let Some(padding) = document
                .attribute(table, "cellpadding")?
                .and_then(parse_pixels_attribute)
            {
                hint("padding", &format!("{padding}px"));
            }
            if table_border(document, table)? > 0.0 {
                hint("border", "1px inset #808080");
            }
        }
    }

    if matches!(tag, "ol" | "ul" | "li") {
        let keyword = attribute("type")?.and_then(|value| match value.trim() {
            "1" => Some("decimal"),
            "a" => Some("lower-alpha"),
            "A" => Some("upper-alpha"),
            "i" => Some("lower-roman"),
            "I" => Some("upper-roman"),
            other => ["disc", "circle", "square"]
                .into_iter()
                .find(|keyword| other.eq_ignore_ascii_case(keyword)),
        });
        if let Some(keyword) = keyword {
            hint("list-style-type", keyword);
        }
    }
    Ok(hints)
}

/// The direction of the first letter inside an element, for `dir=auto`. Parts
/// with a direction of their own do not count.
fn content_direction(document: &Document, element: NodeId) -> Result<&'static str, StyleError> {
    let mut stack = vec![element];
    while let Some(id) = stack.pop() {
        let node = document.node(id)?;
        match node.kind() {
            NodeKind::Text(text) => {
                let first = text
                    .chars()
                    .find(|&ch| ch.is_alphabetic() || matches!(ch, '\u{200e}' | '\u{200f}'));
                match first {
                    // Hebrew, Arabic, and other scripts of the Middle East.
                    Some(
                        '\u{590}'..='\u{8ff}'
                        | '\u{200f}'
                        | '\u{fb1d}'..='\u{fdff}'
                        | '\u{fe70}'..='\u{feff}'
                        | '\u{10800}'..='\u{10fff}'
                        | '\u{1e800}'..='\u{1efff}',
                    ) => return Ok("rtl"),
                    Some(_) => return Ok("ltr"),
                    None => {}
                }
            }
            NodeKind::Element(data) => {
                let is_separate = id != element
                    && (matches!(data.name(), "bdi" | "script" | "style" | "textarea")
                        || data.attribute("dir").is_some());
                if !is_separate {
                    stack.extend(node.children().iter().rev());
                }
            }
            _ => {}
        }
    }
    Ok("ltr")
}

/// A size in SVG is a CSS length that can lack its unit.
fn parse_svg_length(value: &str) -> String {
    let value = value.trim();
    if value.parse::<f32>().is_ok() {
        format!("{value}px")
    } else {
        value.to_owned()
    }
}

/// The `border` attribute of a table. Without a valid number it means 1.
fn table_border(document: &Document, table: NodeId) -> Result<f32, StyleError> {
    Ok(document
        .attribute(table, "border")?
        .map_or(0.0, |value| parse_pixels_attribute(value).unwrap_or(1.0)))
}

fn parse_pixels_attribute(value: &str) -> Option<f32> {
    let value = value.trim_start();
    let end = value
        .find(|ch: char| !ch.is_ascii_digit())
        .unwrap_or(value.len());
    value[..end].parse().ok()
}

/// A color as in `bgcolor`: like CSS, but the `#` can be missing.
fn parse_legacy_color(value: &str) -> Option<String> {
    let value = value.trim();
    [value.to_owned(), format!("#{value}")]
        .into_iter()
        .find(|color| Color::parse(&parse_component_values(color)).is_some())
}

/// HTML's rules for parsing dimension values: a leading number, optionally
/// followed by `%`; anything after it is ignored. Returns a CSS length.
fn parse_dimension_attribute(value: &str) -> Option<String> {
    let value = value.trim_start();
    let end = value
        .find(|ch: char| !ch.is_ascii_digit() && ch != '.')
        .unwrap_or(value.len());
    let number: f32 = value[..end].parse().ok()?;
    let unit = if value[end..].starts_with('%') {
        "%"
    } else {
        "px"
    };
    number.is_finite().then(|| format!("{number}{unit}"))
}

/// Decorations are not inherited, but a decorated element also decorates the
/// text of its descendants, except inside atomic inlines and out-of-flow boxes.
fn propagate_text_decorations(
    style: &mut ComputedStyle,
    element: NodeId,
    parent: Option<&ComputedStyle>,
) {
    let isolated = matches!(style.position, Position::Absolute | Position::Fixed)
        || style.float != Float::None
        || matches!(
            style.display,
            Display::InlineBlock | Display::InlineFlex | Display::InlineGrid | Display::InlineTable
        );
    let parent = parent.filter(|_| !isolated);
    let line = style.text_decoration_line;
    style.underline = if line.underline {
        Some(element)
    } else {
        parent.and_then(|parent| parent.underline)
    };
    style.line_through = if line.line_through {
        Some(element)
    } else {
        parent.and_then(|parent| parent.line_through)
    };
}

/// The winning `direction` among declarations in ascending priority order.
fn cascade_direction(
    matched: &[MatchedDeclaration<'_>],
    custom_properties: &BTreeMap<String, String>,
    parent: Option<&ComputedStyle>,
) -> Direction {
    let inherited = parent.map_or(Direction::Ltr, |parent| parent.direction);
    let mut direction = inherited;
    for item in matched {
        if item.declaration.name != "direction" {
            continue;
        }
        let value = &item.declaration.value;
        let entries = match substitute_vars(value, custom_properties, &mut Vec::new(), 0) {
            Some(values) => parse_declaration_value("direction", &values),
            None => None,
        };
        match entries.as_deref() {
            Some([(_, SpecifiedValue::Direction(value))]) => direction = *value,
            Some([(_, SpecifiedValue::CssWide(CssWideKeyword::Initial))]) => {
                direction = Direction::Ltr;
            }
            Some(_) => direction = inherited,
            None if contains_var_function(value) => direction = inherited,
            None => {}
        }
    }
    direction
}

fn apply_unset(name: &str, winners: &mut HashMap<Longhand, SpecifiedValue>) {
    if let Some(longhand) = Longhand::from_name(name) {
        winners.insert(longhand, SpecifiedValue::CssWide(CssWideKeyword::Unset));
    } else if let Some(longhands) = shorthand_longhands_for(name) {
        for &longhand in longhands {
            winners.insert(longhand, SpecifiedValue::CssWide(CssWideKeyword::Unset));
        }
    }
}

pub(crate) fn contains_var_function(values: &[ComponentValue]) -> bool {
    values.iter().any(|value| match value {
        ComponentValue::Function { name, arguments } => {
            name.eq_ignore_ascii_case("var") || contains_var_function(arguments)
        }
        ComponentValue::Block { values, .. } => contains_var_function(values),
        ComponentValue::Token(_) => false,
    })
}

fn parse_var_arguments(
    arguments: &[ComponentValue],
) -> Option<(String, Option<&[ComponentValue]>)> {
    let comma = arguments
        .iter()
        .position(|value| matches!(value.as_token(), Some(Token::Comma)));
    let (name_part, fallback) = match comma {
        Some(index) => (&arguments[..index], Some(&arguments[index + 1..])),
        None => (arguments, None),
    };
    let name_part = trim_whitespace(name_part);
    if name_part.len() != 1 {
        return None;
    }
    let name = name_part[0].as_ident()?;
    if !name.starts_with("--") {
        return None;
    }
    Some((name.to_owned(), fallback))
}

fn substitute_vars(
    values: &[ComponentValue],
    custom: &BTreeMap<String, String>,
    stack: &mut Vec<String>,
    depth: usize,
) -> Option<Vec<ComponentValue>> {
    if depth > MAX_VAR_DEPTH {
        return None;
    }
    let mut out = Vec::with_capacity(values.len());
    for value in values {
        match value {
            ComponentValue::Function { name, arguments } if name.eq_ignore_ascii_case("var") => {
                let (var_name, fallback) = parse_var_arguments(arguments)?;
                if depth >= MAX_VAR_DEPTH {
                    return None;
                }
                if stack.iter().any(|entry| entry == &var_name) {
                    let fallback = fallback?;
                    out.extend(substitute_vars(fallback, custom, stack, depth + 1)?);
                } else if let Some(resolved) = custom.get(&var_name) {
                    let parsed = parse_component_values(resolved);
                    stack.push(var_name);
                    let substituted = substitute_vars(&parsed, custom, stack, depth + 1)?;
                    stack.pop();
                    out.extend(substituted);
                } else {
                    let fallback = fallback?;
                    let substituted = substitute_vars(fallback, custom, stack, depth + 1)?;
                    out.extend(substituted);
                }
            }
            ComponentValue::Function { name, arguments } => {
                let substituted = substitute_vars(arguments, custom, stack, depth + 1)?;
                out.push(ComponentValue::Function {
                    name: name.clone(),
                    arguments: substituted,
                });
            }
            ComponentValue::Block { kind, values } => {
                let substituted = substitute_vars(values, custom, stack, depth + 1)?;
                out.push(ComponentValue::Block {
                    kind: *kind,
                    values: substituted,
                });
            }
            ComponentValue::Token(token) => out.push(ComponentValue::Token(token.clone())),
        }
    }
    Some(out)
}

/// The custom properties of an element, with the variables in them replaced.
/// Elements without own ones share those of their parent.
fn resolve_custom_properties(
    parent: Option<&ComputedStyle>,
    winners: &BTreeMap<&str, &[ComponentValue]>,
) -> Arc<BTreeMap<String, String>> {
    let inherited = parent.map(|parent| Arc::clone(&parent.custom_properties));
    let inherited = inherited.unwrap_or_default();
    if winners.is_empty() {
        return inherited;
    }
    let mut resolved = (*inherited).clone();
    let mut own: BTreeMap<&str, &[ComponentValue]> = BTreeMap::new();
    for (&name, &values) in winners {
        match CssWideKeyword::parse(values) {
            Some(CssWideKeyword::Initial) => {
                resolved.remove(name);
            }
            Some(CssWideKeyword::Inherit | CssWideKeyword::Unset | CssWideKeyword::Revert) => {}
            None => {
                resolved.remove(name);
                own.insert(name, values);
            }
        }
    }

    let known = CustomProperties {
        own: &own,
        inherited: &resolved,
    };
    let mut cache: BTreeMap<String, String> = BTreeMap::new();
    for name in own.keys() {
        let _ = resolve_custom_key(name, &known, &mut cache, &mut Vec::new(), 0);
    }
    resolved.extend(cache);
    Arc::new(resolved)
}

struct CustomProperties<'a> {
    /// Those of the element itself, which can contain variables.
    own: &'a BTreeMap<&'a str, &'a [ComponentValue]>,
    /// The others, without variables.
    inherited: &'a BTreeMap<String, String>,
}

fn resolve_custom_key(
    name: &str,
    known: &CustomProperties<'_>,
    cache: &mut BTreeMap<String, String>,
    stack: &mut Vec<String>,
    depth: usize,
) -> Option<String> {
    if let Some(value) = cache.get(name) {
        return Some(value.clone());
    }
    if depth > MAX_VAR_DEPTH || stack.iter().any(|entry| entry == name) {
        return None;
    }
    let Some(values) = known.own.get(name) else {
        return known.inherited.get(name).cloned();
    };
    stack.push(name.to_owned());
    let substituted = substitute_vars_raw(values, known, cache, stack, depth + 1)?;
    stack.pop();
    let text = stringify_component_values(&substituted);
    cache.insert(name.to_owned(), text.clone());
    Some(text)
}

fn substitute_vars_raw(
    values: &[ComponentValue],
    known: &CustomProperties<'_>,
    cache: &mut BTreeMap<String, String>,
    stack: &mut Vec<String>,
    depth: usize,
) -> Option<Vec<ComponentValue>> {
    if depth > MAX_VAR_DEPTH {
        return None;
    }
    let mut out = Vec::with_capacity(values.len());
    for value in values {
        match value {
            ComponentValue::Function { name, arguments } if name.eq_ignore_ascii_case("var") => {
                let (var_name, fallback) = parse_var_arguments(arguments)?;
                if depth >= MAX_VAR_DEPTH {
                    return None;
                }
                if stack.iter().any(|entry| entry == &var_name) {
                    let fallback = fallback?;
                    out.extend(substitute_vars_raw(
                        fallback,
                        known,
                        cache,
                        stack,
                        depth + 1,
                    )?);
                } else if known.own.contains_key(var_name.as_str())
                    || known.inherited.contains_key(&var_name)
                {
                    let resolved = resolve_custom_key(&var_name, known, cache, stack, depth + 1)?;
                    out.extend(parse_component_values(&resolved));
                } else {
                    let fallback = fallback?;
                    out.extend(substitute_vars_raw(
                        fallback,
                        known,
                        cache,
                        stack,
                        depth + 1,
                    )?);
                }
            }
            ComponentValue::Function { name, arguments } => {
                let substituted = substitute_vars_raw(arguments, known, cache, stack, depth + 1)?;
                out.push(ComponentValue::Function {
                    name: name.clone(),
                    arguments: substituted,
                });
            }
            ComponentValue::Block { kind, values } => {
                let substituted = substitute_vars_raw(values, known, cache, stack, depth + 1)?;
                out.push(ComponentValue::Block {
                    kind: *kind,
                    values: substituted,
                });
            }
            ComponentValue::Token(token) => out.push(ComponentValue::Token(token.clone())),
        }
    }
    Some(out)
}

fn format_number(value: f64) -> String {
    if !value.is_finite() {
        return "0".to_owned();
    }
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{value:.0}")
    } else {
        let mut text = format!("{value}");
        if text.contains('e') || text.contains('E') {
            text = format!("{value:.6}");
            while text.ends_with('0') {
                text.pop();
            }
            if text.ends_with('.') {
                text.pop();
            }
        }
        text
    }
}

fn escape_string(value: &str) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\a "),
            '\r' | '\u{000C}' => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

fn stringify_component_values(values: &[ComponentValue]) -> String {
    let mut out = String::new();
    for value in values {
        match value {
            ComponentValue::Function { name, arguments } => {
                out.push_str(name);
                out.push('(');
                out.push_str(&stringify_component_values(arguments));
                out.push(')');
            }
            ComponentValue::Block { kind, values } => {
                let (open, close) = match kind {
                    BlockKind::Square => ('[', ']'),
                    BlockKind::Paren => ('(', ')'),
                    BlockKind::Brace => ('{', '}'),
                };
                out.push(open);
                out.push_str(&stringify_component_values(values));
                out.push(close);
            }
            ComponentValue::Token(token) => match token {
                Token::Ident(value) => out.push_str(value),
                Token::Function(name) => {
                    out.push_str(name);
                    out.push('(');
                }
                Token::AtKeyword(name) => {
                    out.push('@');
                    out.push_str(name);
                }
                Token::Hash { value, .. } => {
                    out.push('#');
                    out.push_str(value);
                }
                Token::String(value) => {
                    out.push('"');
                    out.push_str(&escape_string(value));
                    out.push('"');
                }
                Token::BadString => out.push_str("\"\""),
                Token::Url(value) => {
                    out.push_str("url(\"");
                    out.push_str(&escape_string(value));
                    out.push_str("\")");
                }
                Token::BadUrl => out.push_str("url()"),
                Token::Delim(ch) => out.push(*ch),
                Token::Number { value, .. } => out.push_str(&format_number(*value)),
                Token::Percentage(value) => {
                    out.push_str(&format_number(*value));
                    out.push('%');
                }
                Token::Dimension { value, unit, .. } => {
                    out.push_str(&format_number(*value));
                    out.push_str(unit);
                }
                Token::Whitespace => out.push(' '),
                Token::Colon => out.push(':'),
                Token::Semicolon => out.push(';'),
                Token::Comma => out.push(','),
                Token::LeftBracket => out.push('['),
                Token::RightBracket => out.push(']'),
                Token::LeftParen => out.push('('),
                Token::RightParen => out.push(')'),
                Token::LeftBrace => out.push('{'),
                Token::RightBrace => out.push('}'),
                Token::Cdo => out.push_str("<!--"),
                Token::Cdc => out.push_str("-->"),
            },
        }
    }
    out
}

fn resolve_font_size(
    specified: Option<&SpecifiedValue>,
    parent: Option<&ComputedStyle>,
    parent_font_size: f32,
    root_font_size: f32,
    media: &MediaContext,
) -> f32 {
    let initial = 16.0;
    let inherited = parent.map_or(initial, |style| style.font_size);
    match specified {
        None => inherited,
        Some(SpecifiedValue::CssWide(keyword)) => match keyword {
            CssWideKeyword::Initial => initial,
            CssWideKeyword::Inherit | CssWideKeyword::Unset | CssWideKeyword::Revert => {
                if parent.is_some() { inherited } else { initial }
            }
        },
        Some(SpecifiedValue::FontSize(size)) => {
            let resolved = match size {
                SpecifiedFontSize::Keyword(keyword) => match keyword {
                    FontSizeKeyword::XxSmall => 9.0,
                    FontSizeKeyword::XSmall => 10.0,
                    FontSizeKeyword::Small => 13.0,
                    FontSizeKeyword::Medium => 16.0,
                    FontSizeKeyword::Large => 18.0,
                    FontSizeKeyword::XLarge => 24.0,
                    FontSizeKeyword::XxLarge => 32.0,
                },
                SpecifiedFontSize::Smaller => parent_font_size / 1.2,
                SpecifiedFontSize::Larger => parent_font_size * 1.2,
                SpecifiedFontSize::Length(length) => {
                    let context = LengthContext {
                        font_size: parent_font_size,
                        root_font_size,
                        viewport_width: media.width,
                        viewport_height: media.height,
                    };
                    let size = length
                        .resolve(&context, parent_font_size)
                        .unwrap_or(parent_font_size);
                    // Only a calculation can have a negative result.
                    size.max(0.0)
                }
            };
            if resolved.is_finite() && resolved >= 0.0 {
                resolved
            } else {
                inherited
            }
        }
        Some(_) => inherited,
    }
}

fn apply_longhand(
    style: &mut ComputedStyle,
    longhand: Longhand,
    specified: Option<&SpecifiedValue>,
    parent: Option<&ComputedStyle>,
    context: &LengthContext,
) {
    let Some(specified) = specified else {
        return;
    };
    if let SpecifiedValue::CssWide(keyword) = specified {
        match keyword {
            CssWideKeyword::Initial => {
                let initial = ComputedStyle::initial();
                copy_field(style, &initial, longhand);
                if is_border_color(longhand) {
                    set_border_color(style, longhand, style.color);
                }
            }
            CssWideKeyword::Inherit => {
                if let Some(parent) = parent {
                    copy_field(style, parent, longhand);
                } else {
                    let initial = ComputedStyle::initial();
                    copy_field(style, &initial, longhand);
                    if is_border_color(longhand) {
                        set_border_color(style, longhand, style.color);
                    }
                }
            }
            CssWideKeyword::Unset | CssWideKeyword::Revert => {
                if longhand.is_inherited() {
                    if let Some(parent) = parent {
                        copy_field(style, parent, longhand);
                    } else {
                        let initial = ComputedStyle::initial();
                        copy_field(style, &initial, longhand);
                    }
                } else {
                    let initial = ComputedStyle::initial();
                    copy_field(style, &initial, longhand);
                    if is_border_color(longhand) {
                        set_border_color(style, longhand, style.color);
                    }
                }
            }
        }
        return;
    }

    match (longhand, specified) {
        (Longhand::Color, SpecifiedValue::Color(spec)) => {
            let current = parent.map_or(Color::BLACK, |style| style.color);
            style.color = match spec {
                SpecifiedColor::Color(color) => *color,
                SpecifiedColor::CurrentColor => current,
            };
        }
        (Longhand::BackgroundColor, SpecifiedValue::Color(spec)) => {
            style.background_color = resolve_color(*spec, style.color);
        }
        (Longhand::Background(field), SpecifiedValue::Layers(value)) => {
            Arc::make_mut(&mut style.background).set(field, value, context, style.color);
        }
        (Longhand::Mask(field), SpecifiedValue::Layers(value)) => {
            Arc::make_mut(&mut style.mask).set(field, value, context, style.color);
        }
        (Longhand::Visibility, SpecifiedValue::Visibility(value)) => style.visible = *value,
        (Longhand::PointerEvents, SpecifiedValue::PointerEvents(value)) => {
            style.catches_pointer = *value;
        }
        (Longhand::Appearance, SpecifiedValue::Appearance(value)) => {
            style.native_appearance = *value;
        }
        (Longhand::Outline, SpecifiedValue::Outline(value)) => {
            style.shows_focus = *value;
        }
        (Longhand::ZIndex, SpecifiedValue::ZIndex(value)) => style.z_index = *value,
        (Longhand::Transform, SpecifiedValue::Transform(value)) => {
            style.transform = resolve_translations(value.as_deref(), context);
        }
        (Longhand::Translate, SpecifiedValue::Transform(value)) => {
            style.translate = resolve_translations(value.as_deref(), context);
        }
        (Longhand::Display, SpecifiedValue::Display(value)) => style.display = *value,
        (Longhand::Position, SpecifiedValue::Position(value)) => style.position = *value,
        (Longhand::Float, SpecifiedValue::Float(value)) => style.float = *value,
        (Longhand::Clear, SpecifiedValue::Clear(value)) => style.clear = *value,
        (Longhand::Top, SpecifiedValue::Margin(value)) => {
            style.top = resolve_margin(value, context);
        }
        (Longhand::Right, SpecifiedValue::Margin(value)) => {
            style.right = resolve_margin(value, context);
        }
        (Longhand::Bottom, SpecifiedValue::Margin(value)) => {
            style.bottom = resolve_margin(value, context);
        }
        (Longhand::Left, SpecifiedValue::Margin(value)) => {
            style.left = resolve_margin(value, context);
        }
        (Longhand::Width, SpecifiedValue::Size(value)) => {
            style.width = resolve_size(value, context);
        }
        (Longhand::Height, SpecifiedValue::Size(value)) => {
            style.height = resolve_size(value, context);
        }
        (Longhand::MinWidth, SpecifiedValue::Size(value)) => {
            style.min_width = resolve_size(value, context);
        }
        (Longhand::MaxWidth, SpecifiedValue::Size(value)) => {
            style.max_width = resolve_size(value, context);
        }
        (Longhand::MinHeight, SpecifiedValue::Size(value)) => {
            style.min_height = resolve_size(value, context);
        }
        (Longhand::MaxHeight, SpecifiedValue::Size(value)) => {
            style.max_height = resolve_size(value, context);
        }
        (Longhand::BoxSizing, SpecifiedValue::BoxSizing(value)) => style.box_sizing = *value,
        (Longhand::MarginTop, SpecifiedValue::Margin(value)) => {
            style.margin_top = resolve_margin(value, context);
        }
        (Longhand::MarginRight, SpecifiedValue::Margin(value)) => {
            style.margin_right = resolve_margin(value, context);
        }
        (Longhand::MarginBottom, SpecifiedValue::Margin(value)) => {
            style.margin_bottom = resolve_margin(value, context);
        }
        (Longhand::MarginLeft, SpecifiedValue::Margin(value)) => {
            style.margin_left = resolve_margin(value, context);
        }
        (Longhand::PaddingTop, SpecifiedValue::Padding(value)) => {
            style.padding_top = resolve_padding(value, context);
        }
        (Longhand::PaddingRight, SpecifiedValue::Padding(value)) => {
            style.padding_right = resolve_padding(value, context);
        }
        (Longhand::PaddingBottom, SpecifiedValue::Padding(value)) => {
            style.padding_bottom = resolve_padding(value, context);
        }
        (Longhand::PaddingLeft, SpecifiedValue::Padding(value)) => {
            style.padding_left = resolve_padding(value, context);
        }
        (
            Longhand::BorderTopWidth
            | Longhand::BorderRightWidth
            | Longhand::BorderBottomWidth
            | Longhand::BorderLeftWidth,
            SpecifiedValue::BorderWidth(value),
        ) => {
            let width = resolve_border_width(value, context);
            match longhand {
                Longhand::BorderTopWidth => style.border_top_width = width,
                Longhand::BorderRightWidth => style.border_right_width = width,
                Longhand::BorderBottomWidth => style.border_bottom_width = width,
                _ => style.border_left_width = width,
            }
        }
        (_, SpecifiedValue::Radius(radii)) => {
            if let Some(corner) = corner_index(longhand) {
                let radii = radii.each_ref().map(|it| resolve_padding(it, context));
                style.border_radii[corner] = radii;
            }
        }
        (Longhand::BoxShadow, SpecifiedValue::BoxShadow(shadows)) => {
            let shadows = shadows.iter().map(|it| it.compute(context, style.color));
            style.box_shadow = shadows.collect();
        }
        (Longhand::Content, SpecifiedValue::Content(value)) => {
            style.content = value.clone();
        }
        (
            Longhand::BorderTopStyle
            | Longhand::BorderRightStyle
            | Longhand::BorderBottomStyle
            | Longhand::BorderLeftStyle,
            SpecifiedValue::BorderStyle(value),
        ) => match longhand {
            Longhand::BorderTopStyle => style.border_top_style = *value,
            Longhand::BorderRightStyle => style.border_right_style = *value,
            Longhand::BorderBottomStyle => style.border_bottom_style = *value,
            _ => style.border_left_style = *value,
        },
        (
            Longhand::BorderTopColor
            | Longhand::BorderRightColor
            | Longhand::BorderBottomColor
            | Longhand::BorderLeftColor,
            SpecifiedValue::Color(value),
        ) => {
            let color = resolve_color(*value, style.color);
            match longhand {
                Longhand::BorderTopColor => style.border_top_color = color,
                Longhand::BorderRightColor => style.border_right_color = color,
                Longhand::BorderBottomColor => style.border_bottom_color = color,
                _ => style.border_left_color = color,
            }
        }
        (Longhand::FontFamily, SpecifiedValue::FontFamily(value)) => {
            style.font_family = value.clone();
        }
        (Longhand::FontWeight, SpecifiedValue::FontWeight(value)) => {
            let parent_weight = parent.map_or(400, |style| style.font_weight);
            style.font_weight = match value {
                SpecifiedFontWeight::Number(weight) => weight.round().clamp(1.0, 1000.0) as u16,
                SpecifiedFontWeight::Bolder => bolder_weight(parent_weight),
                SpecifiedFontWeight::Lighter => lighter_weight(parent_weight),
            };
        }
        (Longhand::FontStyle, SpecifiedValue::FontStyle(value)) => style.font_style = *value,
        (Longhand::LineHeight, SpecifiedValue::LineHeight(value)) => {
            style.line_height = match value {
                SpecifiedLineHeight::Normal => LineHeight::Normal,
                SpecifiedLineHeight::Number(number) => LineHeight::Number(number.max(0.0)),
                SpecifiedLineHeight::Length(length) => {
                    let height = length.resolve(context, style.font_size);
                    LineHeight::Px(height.unwrap_or(0.0).max(0.0))
                }
            };
        }
        (Longhand::TextAlign, SpecifiedValue::TextAlign(value)) => style.text_align = *value,
        (Longhand::WhiteSpace, SpecifiedValue::WhiteSpace(value)) => style.white_space = *value,
        (Longhand::Direction, SpecifiedValue::Direction(value)) => style.direction = *value,
        (Longhand::UnicodeBidi, SpecifiedValue::UnicodeBidi(value)) => style.unicode_bidi = *value,
        (Longhand::VerticalAlign, SpecifiedValue::VerticalAlign(value)) => {
            style.vertical_align = *value;
        }
        (Longhand::BorderCollapse, SpecifiedValue::BorderCollapse(value)) => {
            style.border_collapse = *value;
        }
        (
            Longhand::BorderSpacing,
            SpecifiedValue::BorderSpacing {
                horizontal,
                vertical,
            },
        ) => {
            style.border_spacing = BorderSpacing {
                horizontal: resolve_length(horizontal, context),
                vertical: resolve_length(vertical, context),
            };
        }
        (Longhand::ListStyleType, SpecifiedValue::ListStyleType(value)) => {
            style.list_style_type = *value;
        }
        (Longhand::TextDecorationLine, SpecifiedValue::TextDecorationLine(value)) => {
            style.text_decoration_line = *value;
        }
        (Longhand::AspectRatio, SpecifiedValue::AspectRatio(value)) => style.aspect_ratio = *value,
        (Longhand::ObjectFit, SpecifiedValue::ObjectFit(value)) => style.object_fit = *value,
        (Longhand::ObjectPosition, SpecifiedValue::ObjectPosition(value)) => {
            style.object_position = value.each_ref().map(|value| value.compute(context));
        }
        (Longhand::OverflowX, SpecifiedValue::Overflow(value)) => style.overflow_x = *value,
        (Longhand::OverflowY, SpecifiedValue::Overflow(value)) => style.overflow_y = *value,
        (Longhand::FlexDirection, SpecifiedValue::FlexDirection(value)) => {
            style.flex_direction = *value;
        }
        (Longhand::FlexWrap, SpecifiedValue::FlexWrap(value)) => style.flex_wrap = *value,
        (Longhand::Opacity, SpecifiedValue::Opacity(value)) => style.opacity = *value,
        (Longhand::FlexGrow, SpecifiedValue::FlexGrow(value)) => style.flex_grow = *value,
        (Longhand::FlexShrink, SpecifiedValue::FlexShrink(value)) => style.flex_shrink = *value,
        (Longhand::FlexBasis, SpecifiedValue::FlexBasis(value)) => {
            style.flex_basis = match value {
                SpecifiedFlexBasis::Auto => FlexBasis::Auto,
                SpecifiedFlexBasis::Content => FlexBasis::Content,
                SpecifiedFlexBasis::Length(length) => match length.compute(context) {
                    LengthPercentage::Length(length) => FlexBasis::Px(length.value.max(0.0)),
                    LengthPercentage::Percent(percent) => FlexBasis::Percent(percent.max(0.0)),
                    LengthPercentage::Calc(calc) => FlexBasis::Calc(calc),
                },
            };
        }
        (Longhand::JustifyContent, SpecifiedValue::JustifyContent(value)) => {
            style.justify_content = *value;
        }
        (Longhand::AlignItems, SpecifiedValue::AlignItems(value)) => {
            style.align_items = *value;
        }
        (Longhand::AlignSelf, SpecifiedValue::AlignSelf(value)) => style.align_self = *value,
        (Longhand::Order, SpecifiedValue::Order(value)) => style.order = *value,
        (
            Longhand::GridTemplateColumns | Longhand::GridTemplateRows,
            SpecifiedValue::GridTemplate(value),
        ) => {
            let resolved = resolve_grid_template(value, context);
            if longhand == Longhand::GridTemplateColumns {
                style.grid_template_columns = resolved;
            } else {
                style.grid_template_rows = resolved;
            }
        }
        (Longhand::GridAutoFlow, SpecifiedValue::GridAutoFlow(value)) => {
            style.grid_auto_flow = *value;
        }
        (Longhand::RowGap, SpecifiedValue::Gap(value)) => {
            style.row_gap = resolve_padding(value, context);
        }
        (Longhand::ColumnGap, SpecifiedValue::Gap(value)) => {
            style.column_gap = resolve_padding(value, context);
        }
        _ => {}
    }
}

/// The place of a corner in [`ComputedStyle::border_radii`].
fn corner_index(longhand: Longhand) -> Option<usize> {
    [
        Longhand::BorderTopLeftRadius,
        Longhand::BorderTopRightRadius,
        Longhand::BorderBottomRightRadius,
        Longhand::BorderBottomLeftRadius,
    ]
    .iter()
    .position(|corner| *corner == longhand)
}

fn is_border_color(longhand: Longhand) -> bool {
    matches!(
        longhand,
        Longhand::BorderTopColor
            | Longhand::BorderRightColor
            | Longhand::BorderBottomColor
            | Longhand::BorderLeftColor
    )
}

fn set_border_color(style: &mut ComputedStyle, longhand: Longhand, color: Color) {
    match longhand {
        Longhand::BorderTopColor => style.border_top_color = color,
        Longhand::BorderRightColor => style.border_right_color = color,
        Longhand::BorderBottomColor => style.border_bottom_color = color,
        Longhand::BorderLeftColor => style.border_left_color = color,
        _ => {}
    }
}

/// Border colors default to `currentColor`; resolve omitted declarations
/// against the element's computed `color` after the whole cascade is applied.
fn default_border_colors(style: &mut ComputedStyle, winners: &HashMap<Longhand, SpecifiedValue>) {
    for longhand in [
        Longhand::BorderTopColor,
        Longhand::BorderRightColor,
        Longhand::BorderBottomColor,
        Longhand::BorderLeftColor,
    ] {
        if !winners.contains_key(&longhand) {
            set_border_color(style, longhand, style.color);
        }
    }
}

pub(crate) fn resolve_color(spec: SpecifiedColor, current: Color) -> Color {
    match spec {
        SpecifiedColor::Color(color) => color,
        SpecifiedColor::CurrentColor => current,
    }
}

pub(crate) fn resolve_size(value: &SpecifiedSize, context: &LengthContext) -> Size {
    match value {
        SpecifiedSize::Auto => Size::Auto,
        SpecifiedSize::Content(size) => Size::Content(*size),
        SpecifiedSize::Length(length) => match length.compute(context) {
            LengthPercentage::Length(length) => Size::Px(length.value.max(0.0)),
            LengthPercentage::Percent(percent) => Size::Percent(percent.max(0.0)),
            LengthPercentage::Calc(calc) => Size::Calc(calc),
        },
    }
}

fn resolve_margin(value: &SpecifiedMargin, context: &LengthContext) -> MarginValue {
    match value {
        SpecifiedMargin::Auto => MarginValue::Auto,
        SpecifiedMargin::Length(length) => resolve_distance(length, context),
    }
}

/// A length or percentage that can be negative.
pub(crate) fn resolve_distance(value: &LengthPercentage, context: &LengthContext) -> MarginValue {
    match value.compute(context) {
        LengthPercentage::Length(length) => MarginValue::Px(length.value),
        LengthPercentage::Percent(percent) => MarginValue::Percent(percent),
        LengthPercentage::Calc(calc) => MarginValue::Calc(calc),
    }
}

fn resolve_translations(
    value: Option<&[[LengthPercentage; 2]]>,
    context: &LengthContext,
) -> Option<Vec<[MarginValue; 2]>> {
    let resolve = |value: &LengthPercentage| resolve_distance(value, context);
    let translations = value?.iter().map(|value| value.each_ref().map(resolve));
    Some(translations.collect())
}

fn resolve_padding(value: &LengthPercentage, context: &LengthContext) -> PaddingValue {
    match value.compute(context) {
        LengthPercentage::Length(length) => PaddingValue::Px(length.value.max(0.0)),
        LengthPercentage::Percent(percent) => PaddingValue::Percent(percent.max(0.0)),
        LengthPercentage::Calc(calc) => PaddingValue::Calc(calc),
    }
}

/// A length without a percentage.
fn resolve_length(value: &LengthPercentage, context: &LengthContext) -> f32 {
    value.resolve(context, 0.0).unwrap_or(0.0).max(0.0)
}

fn resolve_border_width(value: &SpecifiedBorderWidth, context: &LengthContext) -> f32 {
    match value {
        SpecifiedBorderWidth::Thin => 1.0,
        SpecifiedBorderWidth::Medium => 3.0,
        SpecifiedBorderWidth::Thick => 5.0,
        SpecifiedBorderWidth::Length(length) => resolve_length(length, context),
    }
}

fn resolve_grid_template(value: &SpecifiedGridTemplate, context: &LengthContext) -> GridTemplate {
    let SpecifiedGridTemplate::Tracks(tracks) = value else {
        return GridTemplate::None;
    };
    let tracks = tracks.iter().map(|track| match track {
        SpecifiedTrackSize::Length(length) => match length.compute(context) {
            LengthPercentage::Length(length) => TrackSize::Px(length.value.max(0.0)),
            LengthPercentage::Percent(percent) => TrackSize::Percent(percent.max(0.0)),
            LengthPercentage::Calc(calc) => TrackSize::Calc(calc),
        },
        SpecifiedTrackSize::Fr(value) => TrackSize::Fr(value.max(0.0)),
        SpecifiedTrackSize::Auto => TrackSize::Auto,
        SpecifiedTrackSize::MinContent => TrackSize::MinContent,
        SpecifiedTrackSize::MaxContent => TrackSize::MaxContent,
    });
    GridTemplate::Tracks(tracks.collect())
}

fn bolder_weight(parent: u16) -> u16 {
    if parent < 350 {
        400
    } else if parent < 550 {
        700
    } else {
        900
    }
}

fn lighter_weight(parent: u16) -> u16 {
    if parent < 550 {
        100
    } else if parent < 750 {
        400
    } else {
        700
    }
}

fn normalize_border_widths(style: &mut ComputedStyle) {
    if style.border_top_style.suppresses_width() {
        style.border_top_width = 0.0;
    }
    if style.border_right_style.suppresses_width() {
        style.border_right_width = 0.0;
    }
    if style.border_bottom_style.suppresses_width() {
        style.border_bottom_width = 0.0;
    }
    if style.border_left_style.suppresses_width() {
        style.border_left_width = 0.0;
    }
}

fn copy_field(target: &mut ComputedStyle, source: &ComputedStyle, longhand: Longhand) {
    match longhand {
        Longhand::Color => target.color = source.color,
        Longhand::BackgroundColor => target.background_color = source.background_color,
        Longhand::Background(field) => {
            Arc::make_mut(&mut target.background).copy_field(&source.background, field);
        }
        Longhand::Mask(field) => {
            Arc::make_mut(&mut target.mask).copy_field(&source.mask, field);
        }
        Longhand::Visibility => target.visible = source.visible,
        Longhand::PointerEvents => target.catches_pointer = source.catches_pointer,
        Longhand::Appearance => target.native_appearance = source.native_appearance,
        Longhand::Outline => target.shows_focus = source.shows_focus,
        Longhand::ZIndex => target.z_index = source.z_index,
        Longhand::Transform => target.transform.clone_from(&source.transform),
        Longhand::Translate => target.translate.clone_from(&source.translate),
        Longhand::Display => target.display = source.display,
        Longhand::Position => target.position = source.position,
        Longhand::Float => target.float = source.float,
        Longhand::Clear => target.clear = source.clear,
        Longhand::Top => target.top = source.top.clone(),
        Longhand::Right => target.right = source.right.clone(),
        Longhand::Bottom => target.bottom = source.bottom.clone(),
        Longhand::Left => target.left = source.left.clone(),
        Longhand::Width => target.width = source.width.clone(),
        Longhand::Height => target.height = source.height.clone(),
        Longhand::MinWidth => target.min_width = source.min_width.clone(),
        Longhand::MaxWidth => target.max_width = source.max_width.clone(),
        Longhand::MinHeight => target.min_height = source.min_height.clone(),
        Longhand::MaxHeight => target.max_height = source.max_height.clone(),
        Longhand::AspectRatio => target.aspect_ratio = source.aspect_ratio,
        Longhand::ObjectFit => target.object_fit = source.object_fit,
        Longhand::ObjectPosition => target.object_position = source.object_position.clone(),
        Longhand::BoxSizing => target.box_sizing = source.box_sizing,
        Longhand::VerticalAlign => target.vertical_align = source.vertical_align,
        Longhand::BorderCollapse => target.border_collapse = source.border_collapse,
        Longhand::BorderSpacing => target.border_spacing = source.border_spacing,
        Longhand::ListStyleType => target.list_style_type = source.list_style_type,
        Longhand::MarginTop => target.margin_top = source.margin_top.clone(),
        Longhand::MarginRight => target.margin_right = source.margin_right.clone(),
        Longhand::MarginBottom => target.margin_bottom = source.margin_bottom.clone(),
        Longhand::MarginLeft => target.margin_left = source.margin_left.clone(),
        Longhand::PaddingTop => target.padding_top = source.padding_top.clone(),
        Longhand::PaddingRight => target.padding_right = source.padding_right.clone(),
        Longhand::PaddingBottom => target.padding_bottom = source.padding_bottom.clone(),
        Longhand::PaddingLeft => target.padding_left = source.padding_left.clone(),
        Longhand::BorderTopWidth => target.border_top_width = source.border_top_width,
        Longhand::BorderRightWidth => target.border_right_width = source.border_right_width,
        Longhand::BorderBottomWidth => target.border_bottom_width = source.border_bottom_width,
        Longhand::BorderLeftWidth => target.border_left_width = source.border_left_width,
        Longhand::BorderTopStyle => target.border_top_style = source.border_top_style,
        Longhand::BorderRightStyle => target.border_right_style = source.border_right_style,
        Longhand::BorderBottomStyle => target.border_bottom_style = source.border_bottom_style,
        Longhand::BorderLeftStyle => target.border_left_style = source.border_left_style,
        Longhand::BorderTopColor => target.border_top_color = source.border_top_color,
        Longhand::BorderRightColor => target.border_right_color = source.border_right_color,
        Longhand::BorderBottomColor => target.border_bottom_color = source.border_bottom_color,
        Longhand::BorderLeftColor => target.border_left_color = source.border_left_color,
        Longhand::BorderTopLeftRadius
        | Longhand::BorderTopRightRadius
        | Longhand::BorderBottomRightRadius
        | Longhand::BorderBottomLeftRadius => {
            if let Some(corner) = corner_index(longhand) {
                target.border_radii[corner].clone_from(&source.border_radii[corner]);
            }
        }
        Longhand::BoxShadow => target.box_shadow.clone_from(&source.box_shadow),
        Longhand::Content => target.content = source.content.clone(),
        Longhand::FontFamily => target.font_family = source.font_family.clone(),
        Longhand::FontSize => target.font_size = source.font_size,
        Longhand::FontWeight => target.font_weight = source.font_weight,
        Longhand::FontStyle => target.font_style = source.font_style,
        Longhand::LineHeight => target.line_height = source.line_height,
        Longhand::TextAlign => target.text_align = source.text_align,
        Longhand::WhiteSpace => target.white_space = source.white_space,
        Longhand::Direction => target.direction = source.direction,
        Longhand::UnicodeBidi => target.unicode_bidi = source.unicode_bidi,
        Longhand::TextDecorationLine => {
            target.text_decoration_line = source.text_decoration_line;
        }
        Longhand::OverflowX => target.overflow_x = source.overflow_x,
        Longhand::OverflowY => target.overflow_y = source.overflow_y,
        Longhand::FlexDirection => target.flex_direction = source.flex_direction,
        Longhand::FlexWrap => target.flex_wrap = source.flex_wrap,
        Longhand::Opacity => target.opacity = source.opacity,
        Longhand::FlexGrow => target.flex_grow = source.flex_grow,
        Longhand::FlexShrink => target.flex_shrink = source.flex_shrink,
        Longhand::FlexBasis => target.flex_basis = source.flex_basis.clone(),
        Longhand::JustifyContent => target.justify_content = source.justify_content,
        Longhand::AlignItems => target.align_items = source.align_items,
        Longhand::AlignSelf => target.align_self = source.align_self,
        Longhand::Order => target.order = source.order,
        Longhand::GridTemplateColumns => {
            target.grid_template_columns = source.grid_template_columns.clone();
        }
        Longhand::GridTemplateRows => {
            target.grid_template_rows = source.grid_template_rows.clone();
        }
        Longhand::GridAutoFlow => target.grid_auto_flow = source.grid_auto_flow,
        Longhand::RowGap => target.row_gap = source.row_gap.clone(),
        Longhand::ColumnGap => target.column_gap = source.column_gap.clone(),
    }
}
