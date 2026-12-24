//! Tree builder: converts tokenizer tokens into an arena DOM.

use crate::error::HtmlError;
use crate::limits::ParserLimits;
use crate::tokenizer::{Token, TokenAttribute, Tokenizer};
use aegis_dom::{DoctypeData, Document, DocumentLifecycle, DomError, NodeId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InsertionMode {
    Initial,
    BeforeHtml,
    BeforeHead,
    InHead,
    InHeadNoscript,
    AfterHead,
    InBody,
    Text,
    InTable,
    InTableBody,
    InRow,
    InCell,
    InCaption,
    InColumnGroup,
    InTemplate,
    AfterBody,
    AfterAfterBody,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flow {
    Done,
    Reprocess,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Default,
    Button,
    ListItem,
    Table,
}

const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "img", "input",
    "keygen", "link", "meta", "param", "source", "track", "wbr",
];

const IMPLIED_END_TAGS: &[&str] = &[
    "dd", "dt", "li", "optgroup", "option", "p", "rb", "rp", "rt", "rtc",
];

const SPECIAL_ELEMENTS: &[&str] = &[
    "address",
    "applet",
    "area",
    "article",
    "aside",
    "base",
    "basefont",
    "bgsound",
    "blockquote",
    "body",
    "br",
    "button",
    "caption",
    "center",
    "col",
    "colgroup",
    "dd",
    "details",
    "dir",
    "div",
    "dl",
    "dt",
    "embed",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "iframe",
    "img",
    "input",
    "keygen",
    "li",
    "link",
    "listing",
    "main",
    "marquee",
    "menu",
    "meta",
    "nav",
    "noembed",
    "noframes",
    "noscript",
    "object",
    "ol",
    "p",
    "param",
    "plaintext",
    "pre",
    "script",
    "search",
    "section",
    "select",
    "source",
    "style",
    "summary",
    "table",
    "tbody",
    "td",
    "template",
    "textarea",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "track",
    "ul",
    "wbr",
    "xmp",
];

fn is_html_whitespace(ch: char) -> bool {
    matches!(ch, '\t' | '\n' | '\x0C' | '\r' | ' ')
}

fn is_all_whitespace(text: &str) -> bool {
    text.chars().all(is_html_whitespace)
}

fn split_leading_whitespace(text: &str) -> (&str, &str) {
    match text.char_indices().find(|&(_, ch)| !is_html_whitespace(ch)) {
        Some((index, _)) => (&text[..index], &text[index..]),
        None => (text, ""),
    }
}

fn is_void(name: &str) -> bool {
    VOID_ELEMENTS.contains(&name)
}

fn is_heading(name: &str) -> bool {
    matches!(name, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

/// HTML elements that end SVG or MathML content when they start inside it.
const FOREIGN_BREAKOUT_ELEMENTS: &[&str] = &[
    "b",
    "big",
    "blockquote",
    "body",
    "br",
    "center",
    "code",
    "dd",
    "div",
    "dl",
    "dt",
    "em",
    "embed",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "hr",
    "i",
    "img",
    "li",
    "listing",
    "menu",
    "meta",
    "nobr",
    "ol",
    "p",
    "pre",
    "ruby",
    "s",
    "small",
    "span",
    "strike",
    "strong",
    "sub",
    "sup",
    "table",
    "tt",
    "u",
    "ul",
    "var",
];

fn is_foreign_root(name: &str) -> bool {
    matches!(name, "svg" | "math")
}

/// Elements of SVG and MathML that hold HTML or plain text.
fn is_integration_point(name: &str) -> bool {
    matches!(
        name,
        "foreignobject" | "desc" | "title" | "annotation-xml" | "mi" | "mo" | "mn" | "ms" | "mtext"
    )
}

fn is_scope_boundary(scope: Scope, name: &str) -> bool {
    match scope {
        Scope::Default => matches!(
            name,
            "applet"
                | "caption"
                | "html"
                | "table"
                | "td"
                | "th"
                | "marquee"
                | "object"
                | "template"
        ),
        Scope::Button => {
            name == "button"
                || matches!(
                    name,
                    "applet"
                        | "caption"
                        | "html"
                        | "table"
                        | "td"
                        | "th"
                        | "marquee"
                        | "object"
                        | "template"
                )
        }
        Scope::ListItem => {
            matches!(name, "ol" | "ul")
                || matches!(
                    name,
                    "applet"
                        | "caption"
                        | "html"
                        | "table"
                        | "td"
                        | "th"
                        | "marquee"
                        | "object"
                        | "template"
                )
        }
        Scope::Table => matches!(name, "html" | "table" | "template"),
    }
}

/// Replace characters the DOM layer cannot store in a name. Malformed markup
/// must still build a DOM, so such names are repaired rather than rejected.
fn sanitize_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_whitespace() || ch.is_control() || matches!(ch, '/' | '>' | '\0') {
            out.push('\u{FFFD}');
        } else {
            out.push(ch);
        }
    }
    if out.is_empty() {
        out.push('x');
    }
    out
}

pub(crate) struct TreeBuilder {
    doc: Document,
    limits: ParserLimits,
    open: Vec<NodeId>,
    mode: InsertionMode,
    original_mode: InsertionMode,
    head: Option<NodeId>,
    saw_doctype: bool,
    ignore_next_lf: bool,
    finished: bool,
    /// Whether the document has any SVG or MathML.
    has_foreign: bool,
    /// For each open `<template>`, the mode that its content calls for.
    template_modes: Vec<InsertionMode>,
    /// Whether scripts will run, so that `<noscript>` holds nothing but text.
    runs_scripts: bool,
}

impl TreeBuilder {
    pub(crate) fn new(limits: ParserLimits, runs_scripts: bool) -> Self {
        Self {
            doc: Document::new(),
            limits,
            open: Vec::new(),
            mode: InsertionMode::Initial,
            original_mode: InsertionMode::Initial,
            head: None,
            saw_doctype: false,
            ignore_next_lf: false,
            finished: false,
            has_foreign: false,
            template_modes: Vec::new(),
            runs_scripts,
        }
    }

    pub(crate) fn document(&self) -> &Document {
        &self.doc
    }

    pub(crate) fn into_document(self) -> Document {
        self.doc
    }

    pub(crate) fn process_token(
        &mut self,
        token: &Token,
        tokenizer: &mut Tokenizer,
    ) -> Result<(), HtmlError> {
        let mut token = token.clone();
        if self.ignore_next_lf {
            if let Token::Characters(text) = &mut token {
                if let Some(rest) = text.strip_prefix('\n') {
                    *text = rest.to_owned();
                }
            }
            self.ignore_next_lf = false;
        }
        if matches!(&token, Token::Characters(text) if text.is_empty()) {
            return Ok(());
        }

        loop {
            if let Token::Characters(text) = &token {
                match self.mode {
                    InsertionMode::Initial
                    | InsertionMode::BeforeHtml
                    | InsertionMode::BeforeHead => {
                        let (_, rest) = split_leading_whitespace(text);
                        if rest.is_empty() {
                            return Ok(());
                        }
                        if rest.len() != text.len() {
                            token = Token::Characters(rest.to_owned());
                        }
                    }
                    InsertionMode::InHead
                    | InsertionMode::InHeadNoscript
                    | InsertionMode::AfterHead
                    | InsertionMode::InColumnGroup => {
                        let (whitespace, rest) = split_leading_whitespace(text);
                        let whitespace = whitespace.to_owned();
                        let rest = rest.to_owned();
                        if !whitespace.is_empty() {
                            self.insert_text(&whitespace)?;
                        }
                        if rest.is_empty() {
                            return Ok(());
                        }
                        token = Token::Characters(rest);
                    }
                    _ => {}
                }
            }
            if self.mode != InsertionMode::Text && self.in_foreign_content() {
                match self.process_foreign(&token)? {
                    Some(Flow::Done) => return Ok(()),
                    Some(Flow::Reprocess) => continue,
                    None => {}
                }
            }
            if self.process_template_tag(&token)? {
                return Ok(());
            }
            let flow = match self.mode {
                InsertionMode::Initial => self.process_initial(&token)?,
                InsertionMode::BeforeHtml => self.process_before_html(&token)?,
                InsertionMode::BeforeHead => self.process_before_head(&token)?,
                InsertionMode::InHead => self.process_in_head(&token, tokenizer)?,
                InsertionMode::InHeadNoscript => {
                    self.process_in_head_noscript(&token, tokenizer)?
                }
                InsertionMode::AfterHead => self.process_after_head(&token, tokenizer)?,
                InsertionMode::InBody => self.process_in_body(&token, tokenizer)?,
                InsertionMode::Text => self.process_text(&token)?,
                InsertionMode::InTable => self.process_in_table(&token, tokenizer)?,
                InsertionMode::InTableBody => self.process_in_table_body(&token, tokenizer)?,
                InsertionMode::InRow => self.process_in_row(&token, tokenizer)?,
                InsertionMode::InCell => self.process_in_cell(&token, tokenizer)?,
                InsertionMode::InCaption => self.process_in_caption(&token, tokenizer)?,
                InsertionMode::InColumnGroup => self.process_in_column_group(&token, tokenizer)?,
                InsertionMode::InTemplate => self.process_in_template(&token, tokenizer)?,
                InsertionMode::AfterBody => self.process_after_body(&token, tokenizer)?,
                InsertionMode::AfterAfterBody => {
                    self.process_after_after_body(&token, tokenizer)?
                }
            };
            if flow == Flow::Done {
                return Ok(());
            }
        }
    }

    // ------------------------------------------------------------- capacity / helpers

    fn ensure_capacity(&self, additional: u64) -> Result<(), HtmlError> {
        let current = self.doc.live_node_count() as u64;
        if current.saturating_add(additional) > self.limits.max_nodes {
            Err(HtmlError::NodeLimitExceeded {
                max: self.limits.max_nodes,
            })
        } else {
            Ok(())
        }
    }

    fn ensure_depth(&self, depth: u32) -> Result<(), HtmlError> {
        if depth > self.limits.max_depth {
            Err(HtmlError::DepthLimitExceeded {
                max: self.limits.max_depth,
            })
        } else {
            Ok(())
        }
    }

    fn current_node(&self) -> Option<NodeId> {
        self.open.last().copied()
    }

    fn current_or_root(&self) -> NodeId {
        self.current_node().unwrap_or_else(|| self.doc.root())
    }

    fn current_is(&self, name: &str) -> bool {
        self.current_node()
            .is_some_and(|id| self.doc.tag_name(id).is_ok_and(|n| n == name))
    }

    fn current_is_any(&self, names: &[&str]) -> bool {
        self.current_node()
            .is_some_and(|id| self.doc.tag_name(id).is_ok_and(|n| names.contains(&n)))
    }

    fn has_in_scope(&self, target: &str, scope: Scope) -> bool {
        for &id in self.open.iter().rev() {
            let Ok(name) = self.doc.tag_name(id) else {
                continue;
            };
            if name == target {
                return true;
            }
            if is_scope_boundary(scope, name) {
                return false;
            }
        }
        false
    }

    fn has_heading_in_scope(&self) -> bool {
        for &id in self.open.iter().rev() {
            let Ok(name) = self.doc.tag_name(id) else {
                continue;
            };
            if is_heading(name) {
                return true;
            }
            if is_scope_boundary(Scope::Default, name) {
                return false;
            }
        }
        false
    }

    fn clear_back_to(&mut self, names: &[&str]) {
        while let Some(&id) = self.open.last() {
            let stop = self
                .doc
                .tag_name(id)
                .is_ok_and(|name| name == "template" || names.contains(&name));
            if stop {
                break;
            }
            self.open.pop();
        }
    }

    fn pop_until(&mut self, targets: &[&str]) {
        let present = self.open.iter().any(|&id| {
            self.doc
                .tag_name(id)
                .is_ok_and(|name| targets.contains(&name))
        });
        if !present {
            return;
        }
        while let Some(id) = self.open.pop() {
            if self
                .doc
                .tag_name(id)
                .is_ok_and(|name| targets.contains(&name))
            {
                break;
            }
        }
    }

    fn generate_implied_end_tags(&mut self, except: Option<&str>) {
        while let Some(&id) = self.open.last() {
            let should_pop = self
                .doc
                .tag_name(id)
                .is_ok_and(|name| IMPLIED_END_TAGS.contains(&name) && except != Some(name));
            if !should_pop {
                break;
            }
            self.open.pop();
        }
    }

    fn close_p(&mut self) {
        if self.has_in_scope("p", Scope::Button) {
            self.generate_implied_end_tags(Some("p"));
            self.pop_until(&["p"]);
        }
    }

    fn close_head(&mut self) {
        if self.current_is("head") {
            self.open.pop();
        }
    }

    // ------------------------------------------------------------- node creation

    fn create_element_node(
        &mut self,
        name: &str,
        attrs: &[TokenAttribute],
    ) -> Result<NodeId, HtmlError> {
        self.ensure_capacity(1)?;
        let clean = sanitize_name(name);
        let id = self.doc.create_element(&clean)?;
        for attr in attrs {
            if attr.name.is_empty() {
                continue;
            }
            let attr_name = sanitize_name(&attr.name);
            match self.doc.set_attribute(id, &attr_name, &attr.value) {
                Ok(()) | Err(DomError::InvalidName(_)) => {}
                Err(err) => return Err(err.into()),
            }
        }
        Ok(id)
    }

    fn insert_element(
        &mut self,
        name: &str,
        attrs: &[TokenAttribute],
    ) -> Result<NodeId, HtmlError> {
        let parent = self.current_or_root();
        self.ensure_depth(self.open.len() as u32 + 1)?;
        let id = self.create_element_node(name, attrs)?;
        self.doc.append_child(parent, id)?;
        if !is_void(name) {
            self.open.push(id);
        }
        Ok(id)
    }

    /// Whether the current element is part of SVG or MathML.
    fn in_foreign_content(&self) -> bool {
        self.has_foreign
            && self
                .open
                .iter()
                .rev()
                .filter_map(|&id| self.doc.tag_name(id).ok())
                .find(|name| is_foreign_root(name) || is_integration_point(name))
                .is_some_and(is_foreign_root)
    }

    /// Handle a token inside SVG or MathML, where any element can close itself
    /// and none has special content. Returns `None` for tokens that the
    /// insertion mode has to handle.
    fn process_foreign(&mut self, token: &Token) -> Result<Option<Flow>, HtmlError> {
        match token {
            Token::Characters(text) => self.insert_text(text)?,
            Token::Comment(text) => self.insert_comment(self.current_or_root(), text)?,
            Token::Doctype { .. } => {}
            Token::StartTag {
                name,
                attributes,
                self_closing,
            } => {
                let breaks_out = FOREIGN_BREAKOUT_ELEMENTS.contains(&name.as_str())
                    || (name == "font"
                        && attributes
                            .iter()
                            .any(|attr| matches!(attr.name.as_str(), "color" | "face" | "size")));
                if breaks_out {
                    return Ok(Some(self.leave_foreign_content()));
                }
                self.insert_foreign_element(name, attributes, *self_closing)?;
            }
            Token::EndTag { name } if matches!(name.as_str(), "br" | "p") => {
                return Ok(Some(self.leave_foreign_content()));
            }
            Token::EndTag { name } => {
                for index in (0..self.open.len()).rev() {
                    let Ok(open) = self.doc.tag_name(self.open[index]) else {
                        break;
                    };
                    if open == name {
                        self.open.truncate(index);
                        return Ok(Some(Flow::Done));
                    }
                    if is_foreign_root(open) {
                        break;
                    }
                }
                return Ok(None);
            }
        }
        Ok(Some(Flow::Done))
    }

    fn leave_foreign_content(&mut self) -> Flow {
        while self.in_foreign_content() {
            self.open.pop();
        }
        Flow::Reprocess
    }

    fn insert_foreign_element(
        &mut self,
        name: &str,
        attrs: &[TokenAttribute],
        self_closing: bool,
    ) -> Result<(), HtmlError> {
        self.has_foreign = true;
        let parent = self.current_or_root();
        self.ensure_depth(self.open.len() as u32 + 1)?;
        let id = self.create_element_node(name, attrs)?;
        self.doc.append_child(parent, id)?;
        if !self_closing {
            self.open.push(id);
        }
        Ok(())
    }

    fn insert_root_html(&mut self, attrs: &[TokenAttribute]) -> Result<NodeId, HtmlError> {
        self.ensure_depth(1)?;
        let id = self.create_element_node("html", attrs)?;
        self.doc.append_child(self.doc.root(), id)?;
        self.open.push(id);
        Ok(id)
    }

    fn insert_doctype(&mut self, token: &Token) -> Result<(), HtmlError> {
        let Token::Doctype {
            name,
            public_id,
            system_id,
            ..
        } = token
        else {
            return Ok(());
        };
        self.ensure_capacity(1)?;
        let id = self.doc.create_doctype(DoctypeData {
            name: name.clone().unwrap_or_default(),
            public_id: public_id.clone().unwrap_or_default(),
            system_id: system_id.clone().unwrap_or_default(),
        });
        self.doc.append_child(self.doc.root(), id)?;
        Ok(())
    }

    fn insert_comment(&mut self, parent: NodeId, data: &str) -> Result<(), HtmlError> {
        self.ensure_capacity(1)?;
        let id = self.doc.create_comment(data);
        self.doc.append_child(parent, id)?;
        Ok(())
    }

    fn insert_text(&mut self, text: &str) -> Result<(), HtmlError> {
        if text.is_empty() {
            return Ok(());
        }
        let parent = self.current_node().ok_or_else(|| {
            DomError::InvariantViolation("text token without a current element".to_owned())
        })?;
        let last_is_text = self
            .doc
            .node(parent)?
            .last_child()
            .is_some_and(|last| self.doc.node(last).is_ok_and(|node| node.kind().is_text()));
        if !last_is_text {
            self.ensure_capacity(1)?;
        }
        self.doc.append_text(parent, text)?;
        Ok(())
    }

    fn begin_text_state(&mut self, tokenizer: &mut Tokenizer, rcdata: bool) {
        if rcdata {
            tokenizer.set_rcdata();
        } else {
            tokenizer.set_rawtext();
        }
        self.original_mode = self.mode;
        self.mode = InsertionMode::Text;
    }

    fn enter_text_element(
        &mut self,
        token: &Token,
        tokenizer: &mut Tokenizer,
        rcdata: bool,
    ) -> Result<(), HtmlError> {
        let Token::StartTag {
            name,
            attributes: attrs,
            ..
        } = token
        else {
            return Ok(());
        };
        self.insert_element(name, attrs)?;
        self.begin_text_state(tokenizer, rcdata);
        Ok(())
    }

    fn reset_insertion_mode(&mut self) {
        for &id in self.open.iter().rev() {
            let Ok(name) = self.doc.tag_name(id) else {
                continue;
            };
            match name {
                "template" => {
                    let mode = self.template_modes.last().copied();
                    self.mode = mode.unwrap_or(InsertionMode::InBody);
                    return;
                }
                "td" | "th" => {
                    self.mode = InsertionMode::InCell;
                    return;
                }
                "tr" => {
                    self.mode = InsertionMode::InRow;
                    return;
                }
                "tbody" | "thead" | "tfoot" => {
                    self.mode = InsertionMode::InTableBody;
                    return;
                }
                "caption" => {
                    self.mode = InsertionMode::InCaption;
                    return;
                }
                "colgroup" => {
                    self.mode = InsertionMode::InColumnGroup;
                    return;
                }
                "table" => {
                    self.mode = InsertionMode::InTable;
                    return;
                }
                "head" => {
                    self.mode = InsertionMode::InHead;
                    return;
                }
                "body" => {
                    self.mode = InsertionMode::InBody;
                    return;
                }
                "html" => {
                    self.mode = if self.head.is_some() {
                        InsertionMode::AfterHead
                    } else {
                        InsertionMode::BeforeHead
                    };
                    return;
                }
                _ => {}
            }
        }
        self.mode = InsertionMode::InBody;
    }

    // ------------------------------------------------------------- simple modes

    fn process_initial(&mut self, token: &Token) -> Result<Flow, HtmlError> {
        match token {
            Token::Characters(text) if is_all_whitespace(text) => return Ok(Flow::Done),
            Token::Comment(text) => {
                self.insert_comment(self.doc.root(), text)?;
                return Ok(Flow::Done);
            }
            Token::Doctype { .. } => {
                if !self.saw_doctype {
                    self.insert_doctype(token)?;
                    self.saw_doctype = true;
                }
                return Ok(Flow::Done);
            }
            _ => {}
        }
        self.mode = InsertionMode::BeforeHtml;
        Ok(Flow::Reprocess)
    }

    fn process_before_html(&mut self, token: &Token) -> Result<Flow, HtmlError> {
        match token {
            Token::Doctype { .. } => return Ok(Flow::Done),
            Token::Comment(text) => {
                self.insert_comment(self.doc.root(), text)?;
                return Ok(Flow::Done);
            }
            Token::Characters(text) if is_all_whitespace(text) => return Ok(Flow::Done),
            Token::StartTag {
                name,
                attributes: attrs,
                ..
            } if name == "html" => {
                self.insert_root_html(attrs)?;
                self.mode = InsertionMode::BeforeHead;
                return Ok(Flow::Done);
            }
            Token::EndTag { name } if !matches!(name.as_str(), "head" | "body" | "html" | "br") => {
                return Ok(Flow::Done);
            }
            _ => {}
        }
        self.insert_root_html(&[])?;
        self.mode = InsertionMode::BeforeHead;
        Ok(Flow::Reprocess)
    }

    fn process_before_head(&mut self, token: &Token) -> Result<Flow, HtmlError> {
        match token {
            Token::Characters(text) if is_all_whitespace(text) => return Ok(Flow::Done),
            Token::Comment(text) => {
                let parent = self.current_or_root();
                self.insert_comment(parent, text)?;
                return Ok(Flow::Done);
            }
            Token::Doctype { .. } => return Ok(Flow::Done),
            Token::StartTag { name, .. } if name == "html" => return Ok(Flow::Done),
            Token::StartTag {
                name,
                attributes: attrs,
                ..
            } if name == "head" => {
                let id = self.insert_element("head", attrs)?;
                self.head = Some(id);
                self.mode = InsertionMode::InHead;
                return Ok(Flow::Done);
            }
            Token::EndTag { name } if !matches!(name.as_str(), "head" | "body" | "html" | "br") => {
                return Ok(Flow::Done);
            }
            _ => {}
        }
        let id = self.insert_element("head", &[])?;
        self.head = Some(id);
        self.mode = InsertionMode::InHead;
        Ok(Flow::Reprocess)
    }

    fn process_in_head(
        &mut self,
        token: &Token,
        tokenizer: &mut Tokenizer,
    ) -> Result<Flow, HtmlError> {
        match token {
            Token::Characters(text) if is_all_whitespace(text) => {
                self.insert_text(text)?;
                return Ok(Flow::Done);
            }
            Token::Comment(text) => {
                let parent = self.current_or_root();
                self.insert_comment(parent, text)?;
                return Ok(Flow::Done);
            }
            Token::Doctype { .. } => return Ok(Flow::Done),
            Token::StartTag {
                name,
                attributes: attrs,
                ..
            } => match name.as_str() {
                "html" | "head" => return Ok(Flow::Done),
                "base" | "basefont" | "bgsound" | "link" | "meta" => {
                    self.insert_element(name, attrs)?;
                    return Ok(Flow::Done);
                }
                "title" => {
                    self.enter_text_element(token, tokenizer, true)?;
                    return Ok(Flow::Done);
                }
                "noframes" | "style" | "script" => {
                    self.enter_text_element(token, tokenizer, false)?;
                    return Ok(Flow::Done);
                }
                "noscript" if self.runs_scripts => {
                    self.enter_text_element(token, tokenizer, false)?;
                    return Ok(Flow::Done);
                }
                "noscript" => {
                    self.insert_element(name, attrs)?;
                    self.mode = InsertionMode::InHeadNoscript;
                    return Ok(Flow::Done);
                }
                _ => {}
            },
            Token::EndTag { name } => match name.as_str() {
                "head" => {
                    self.close_head();
                    self.mode = InsertionMode::AfterHead;
                    return Ok(Flow::Done);
                }
                "body" | "html" | "br" => {
                    self.close_head();
                    self.mode = InsertionMode::AfterHead;
                    return Ok(Flow::Reprocess);
                }
                _ => return Ok(Flow::Done),
            },
            _ => {}
        }
        self.close_head();
        self.mode = InsertionMode::AfterHead;
        Ok(Flow::Reprocess)
    }

    /// Inside of `<noscript>` in the head, if scripts do not run. Everything that a
    /// head cannot have ends both.
    fn process_in_head_noscript(
        &mut self,
        token: &Token,
        tokenizer: &mut Tokenizer,
    ) -> Result<Flow, HtmlError> {
        match token {
            Token::Characters(text) if !is_all_whitespace(text) => {}
            Token::Characters(_) | Token::Comment(_) | Token::Doctype { .. } => {
                return self.process_in_head(token, tokenizer);
            }
            Token::StartTag { name, .. } => match name.as_str() {
                "html" | "head" | "noscript" => return Ok(Flow::Done),
                "basefont" | "bgsound" | "link" | "meta" | "noframes" | "style" => {
                    return self.process_in_head(token, tokenizer);
                }
                _ => {}
            },
            Token::EndTag { name } if name == "noscript" => {
                self.pop_until(&["noscript"]);
                self.mode = InsertionMode::InHead;
                return Ok(Flow::Done);
            }
            Token::EndTag { name } if name != "br" => return Ok(Flow::Done),
            _ => {}
        }
        self.pop_until(&["noscript"]);
        self.mode = InsertionMode::InHead;
        Ok(Flow::Reprocess)
    }

    fn process_text(&mut self, token: &Token) -> Result<Flow, HtmlError> {
        match token {
            Token::Characters(text) => self.insert_text(text)?,
            Token::EndTag { .. } => {
                if self.open.len() > 1 {
                    self.open.pop();
                }
                self.mode = self.original_mode;
            }
            Token::Doctype { .. } | Token::StartTag { .. } | Token::Comment(_) => {}
        }
        Ok(Flow::Done)
    }

    fn process_after_head(
        &mut self,
        token: &Token,
        tokenizer: &mut Tokenizer,
    ) -> Result<Flow, HtmlError> {
        match token {
            Token::Characters(text) if is_all_whitespace(text) => {
                self.insert_text(text)?;
                return Ok(Flow::Done);
            }
            Token::Comment(text) => {
                let parent = self.current_or_root();
                self.insert_comment(parent, text)?;
                return Ok(Flow::Done);
            }
            Token::Doctype { .. } => return Ok(Flow::Done),
            Token::StartTag {
                name,
                attributes: attrs,
                ..
            } => match name.as_str() {
                "html" => return Ok(Flow::Done),
                "body" => {
                    self.insert_element("body", attrs)?;
                    self.mode = InsertionMode::InBody;
                    return Ok(Flow::Done);
                }
                "head" => return Ok(Flow::Done),
                "base" | "basefont" | "bgsound" | "link" | "meta" | "noframes" | "script"
                | "style" | "title" => {
                    // They belong to the head, although it is closed.
                    let Some(head) = self.head else {
                        return Ok(Flow::Done);
                    };
                    self.open.push(head);
                    let flow = self.process_in_head(token, tokenizer)?;
                    self.open.retain(|&node| node != head);
                    return Ok(flow);
                }
                _ => {}
            },
            Token::EndTag { name } if !matches!(name.as_str(), "body" | "html" | "br") => {
                return Ok(Flow::Done);
            }
            _ => {}
        }
        self.insert_element("body", &[])?;
        self.mode = InsertionMode::InBody;
        Ok(Flow::Reprocess)
    }

    // ------------------------------------------------------------- templates

    /// Open or close a `<template>`. Its content stays below the element; it is
    /// up to the user of the document to keep it apart. Returns false if the
    /// token is something else.
    fn process_template_tag(&mut self, token: &Token) -> Result<bool, HtmlError> {
        let can_open = !matches!(
            self.mode,
            InsertionMode::Initial
                | InsertionMode::BeforeHtml
                | InsertionMode::BeforeHead
                | InsertionMode::InHeadNoscript
                | InsertionMode::AfterHead
                | InsertionMode::Text
                | InsertionMode::AfterBody
                | InsertionMode::AfterAfterBody
        );
        match token {
            Token::StartTag {
                name, attributes, ..
            } if name == "template" && can_open => {
                self.insert_element(name, attributes)?;
                self.template_modes.push(InsertionMode::InTemplate);
                self.mode = InsertionMode::InTemplate;
                Ok(true)
            }
            Token::EndTag { name } if name == "template" && !self.template_modes.is_empty() => {
                if self.mode == InsertionMode::Text {
                    return Ok(false);
                }
                self.pop_until(&["template"]);
                self.template_modes.pop();
                self.reset_insertion_mode();
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// The first tag decides whether a template holds parts of a table.
    fn process_in_template(
        &mut self,
        token: &Token,
        tokenizer: &mut Tokenizer,
    ) -> Result<Flow, HtmlError> {
        let mode = match token {
            Token::StartTag { name, .. } => match name.as_str() {
                "caption" | "colgroup" | "tbody" | "tfoot" | "thead" | "col" => {
                    InsertionMode::InTable
                }
                "tr" => InsertionMode::InTableBody,
                "td" | "th" => InsertionMode::InRow,
                "base" | "basefont" | "bgsound" | "link" | "meta" | "noframes" | "script"
                | "style" | "title" => return self.process_in_body(token, tokenizer),
                _ => InsertionMode::InBody,
            },
            _ => return self.process_in_body(token, tokenizer),
        };
        self.mode = mode;
        if let Some(last) = self.template_modes.last_mut() {
            *last = mode;
        }
        Ok(Flow::Reprocess)
    }

    // ------------------------------------------------------------- in body

    fn process_in_body(
        &mut self,
        token: &Token,
        tokenizer: &mut Tokenizer,
    ) -> Result<Flow, HtmlError> {
        match token {
            Token::Characters(text) => {
                self.insert_text(text)?;
                Ok(Flow::Done)
            }
            Token::Comment(text) => {
                let parent = self.current_or_root();
                self.insert_comment(parent, text)?;
                Ok(Flow::Done)
            }
            Token::Doctype { .. } => Ok(Flow::Done),
            Token::StartTag {
                name,
                attributes: attrs,
                ..
            } => {
                self.in_body_start(token, name, attrs, tokenizer)?;
                Ok(Flow::Done)
            }
            Token::EndTag { name } => self.in_body_end(name),
        }
    }

    fn in_body_start(
        &mut self,
        token: &Token,
        name: &str,
        attrs: &[TokenAttribute],
        tokenizer: &mut Tokenizer,
    ) -> Result<(), HtmlError> {
        match name {
            "html" | "body" => {}
            "base" | "basefont" | "bgsound" | "link" | "meta" => {
                self.insert_element(name, attrs)?;
            }
            "title" => self.enter_text_element(token, tokenizer, true)?,
            "noframes" | "style" | "script" => {
                self.enter_text_element(token, tokenizer, false)?;
            }
            "noscript" if self.runs_scripts => {
                self.enter_text_element(token, tokenizer, false)?;
            }
            "address" | "article" | "aside" | "blockquote" | "center" | "details" | "dialog"
            | "dir" | "div" | "dl" | "fieldset" | "figcaption" | "figure" | "footer" | "header"
            | "hgroup" | "main" | "menu" | "nav" | "ol" | "p" | "section" | "summary" | "ul"
            | "search" => {
                self.close_p();
                self.insert_element(name, attrs)?;
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.close_p();
                if self.current_is_any(&["h1", "h2", "h3", "h4", "h5", "h6"]) {
                    self.open.pop();
                }
                self.insert_element(name, attrs)?;
            }
            "pre" | "listing" => {
                self.close_p();
                self.insert_element(name, attrs)?;
                self.ignore_next_lf = true;
            }
            "form" => {
                self.close_p();
                self.insert_element(name, attrs)?;
            }
            "li" => {
                self.close_p();
                if self.has_in_scope("li", Scope::ListItem) {
                    self.generate_implied_end_tags(Some("li"));
                    self.pop_until(&["li"]);
                }
                self.insert_element(name, attrs)?;
            }
            "dd" | "dt" => {
                self.close_p();
                if self.has_in_scope("dd", Scope::Default)
                    || self.has_in_scope("dt", Scope::Default)
                {
                    self.generate_implied_end_tags(None);
                    self.pop_until(&["dd", "dt"]);
                }
                self.insert_element(name, attrs)?;
            }
            "plaintext" => {
                self.close_p();
                self.insert_element(name, attrs)?;
                tokenizer.set_plaintext();
            }
            "button" => {
                if self.has_in_scope("button", Scope::Default) {
                    self.generate_implied_end_tags(None);
                    self.pop_until(&["button"]);
                }
                self.insert_element(name, attrs)?;
            }
            "table" => {
                self.close_p();
                self.insert_element(name, attrs)?;
                self.mode = InsertionMode::InTable;
            }
            "area" | "br" | "embed" | "img" | "keygen" | "wbr" | "param" | "source" | "track"
            | "input" => {
                self.insert_element(name, attrs)?;
            }
            "hr" => {
                self.close_p();
                self.insert_element(name, attrs)?;
            }
            "image" => {
                self.close_p();
                self.insert_element("img", attrs)?;
            }
            "textarea" => {
                self.insert_element(name, attrs)?;
                self.ignore_next_lf = true;
                self.begin_text_state(tokenizer, true);
            }
            "xmp" => {
                self.close_p();
                self.insert_element(name, attrs)?;
                self.begin_text_state(tokenizer, false);
            }
            "iframe" | "noembed" => {
                self.insert_element(name, attrs)?;
                self.begin_text_state(tokenizer, false);
            }
            "select" => {
                self.insert_element(name, attrs)?;
            }
            "optgroup" | "option" => {
                if self.current_is("option") {
                    self.open.pop();
                }
                self.insert_element(name, attrs)?;
            }
            "rb" | "rtc" => {
                if self.has_in_scope("ruby", Scope::Default) {
                    self.generate_implied_end_tags(None);
                }
                self.insert_element(name, attrs)?;
            }
            "rp" | "rt" => {
                if self.has_in_scope("ruby", Scope::Default) {
                    self.generate_implied_end_tags(Some("rtc"));
                }
                self.insert_element(name, attrs)?;
            }
            "caption" | "col" | "colgroup" | "frame" | "head" | "tbody" | "td" | "tfoot" | "th"
            | "thead" | "tr" => {}
            "svg" | "math" => {
                let self_closing = matches!(
                    token,
                    Token::StartTag {
                        self_closing: true,
                        ..
                    }
                );
                self.insert_foreign_element(name, attrs, self_closing)?;
            }
            _ => {
                self.insert_element(name, attrs)?;
            }
        }
        Ok(())
    }

    fn in_body_end(&mut self, name: &str) -> Result<Flow, HtmlError> {
        match name {
            "body" => {
                if self.has_in_scope("body", Scope::Default) {
                    self.mode = InsertionMode::AfterBody;
                }
            }
            "html" => {
                if self.has_in_scope("body", Scope::Default) {
                    self.mode = InsertionMode::AfterBody;
                    return Ok(Flow::Reprocess);
                }
            }
            "p" => {
                if self.has_in_scope("p", Scope::Button) {
                    self.generate_implied_end_tags(Some("p"));
                    self.pop_until(&["p"]);
                } else {
                    self.insert_element("p", &[])?;
                    self.pop_until(&["p"]);
                }
            }
            "li" => {
                if self.has_in_scope("li", Scope::ListItem) {
                    self.generate_implied_end_tags(Some("li"));
                    self.pop_until(&["li"]);
                }
            }
            "dd" | "dt" => {
                if self.has_in_scope(name, Scope::Default) {
                    self.generate_implied_end_tags(Some(name));
                    self.pop_until(&[name]);
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                if self.has_heading_in_scope() {
                    self.generate_implied_end_tags(None);
                    self.pop_until(&["h1", "h2", "h3", "h4", "h5", "h6"]);
                }
            }
            "form" => {
                if self.has_in_scope("form", Scope::Default) {
                    self.generate_implied_end_tags(None);
                    self.pop_until(&["form"]);
                }
            }
            "br" => {
                self.insert_element("br", &[])?;
            }
            "address" | "article" | "aside" | "blockquote" | "button" | "center" | "details"
            | "dialog" | "dir" | "div" | "dl" | "fieldset" | "figcaption" | "figure" | "footer"
            | "header" | "hgroup" | "listing" | "main" | "menu" | "nav" | "ol" | "pre"
            | "search" | "section" | "summary" | "ul" | "applet" | "marquee" | "object" => {
                if self.has_in_scope(name, Scope::Default) {
                    self.generate_implied_end_tags(Some(name));
                    self.pop_until(&[name]);
                }
            }
            "table" => {
                if self.has_in_scope("table", Scope::Table) {
                    self.pop_until(&["table"]);
                    self.reset_insertion_mode();
                }
            }
            "select" => {
                if self.has_in_scope("select", Scope::Default) {
                    self.pop_until(&["select"]);
                }
            }
            "option" => {
                if self.has_in_scope("option", Scope::Default) {
                    self.pop_until(&["option"]);
                }
            }
            "optgroup" => {
                if self.has_in_scope("optgroup", Scope::Default) {
                    if self.current_is("option") {
                        self.open.pop();
                    }
                    self.pop_until(&["optgroup"]);
                }
            }
            "caption" | "col" | "colgroup" | "tbody" | "td" | "tfoot" | "th" | "thead" | "tr"
            | "template" => {}
            _ => {
                let matching = self
                    .open
                    .iter()
                    .rposition(|&id| self.doc.tag_name(id).is_ok_and(|n| n == name));
                if let Some(index) = matching {
                    let blocked = self.open[index + 1..].iter().any(|&id| {
                        self.doc
                            .tag_name(id)
                            .is_ok_and(|n| SPECIAL_ELEMENTS.contains(&n))
                    });
                    if !blocked {
                        self.generate_implied_end_tags(Some(name));
                        self.pop_until(&[name]);
                    }
                }
            }
        }
        Ok(Flow::Done)
    }

    // ------------------------------------------------------------- tables

    fn close_cell(&mut self) {
        self.generate_implied_end_tags(None);
        self.pop_until(&["td", "th"]);
        self.clear_back_to(&["tr", "html"]);
        self.mode = InsertionMode::InRow;
    }

    fn process_in_table(
        &mut self,
        token: &Token,
        tokenizer: &mut Tokenizer,
    ) -> Result<Flow, HtmlError> {
        match token {
            Token::Characters(text) => {
                self.insert_text(text)?;
                Ok(Flow::Done)
            }
            Token::Comment(text) => {
                let parent = self.current_or_root();
                self.insert_comment(parent, text)?;
                Ok(Flow::Done)
            }
            Token::Doctype { .. } => Ok(Flow::Done),
            Token::StartTag {
                name,
                attributes: attrs,
                ..
            } => match name.as_str() {
                "caption" => {
                    self.clear_back_to(&["table", "html"]);
                    self.insert_element("caption", attrs)?;
                    self.mode = InsertionMode::InCaption;
                    Ok(Flow::Done)
                }
                "colgroup" => {
                    self.clear_back_to(&["table", "html"]);
                    self.insert_element("colgroup", attrs)?;
                    self.mode = InsertionMode::InColumnGroup;
                    Ok(Flow::Done)
                }
                "col" => {
                    self.clear_back_to(&["table", "html"]);
                    self.insert_element("colgroup", &[])?;
                    self.mode = InsertionMode::InColumnGroup;
                    Ok(Flow::Reprocess)
                }
                "tbody" | "tfoot" | "thead" => {
                    self.clear_back_to(&["table", "html"]);
                    self.insert_element(name, attrs)?;
                    self.mode = InsertionMode::InTableBody;
                    Ok(Flow::Done)
                }
                "td" | "th" | "tr" => {
                    self.clear_back_to(&["table", "html"]);
                    self.insert_element("tbody", &[])?;
                    self.mode = InsertionMode::InTableBody;
                    Ok(Flow::Reprocess)
                }
                "table" => {
                    if self.has_in_scope("table", Scope::Table) {
                        self.pop_until(&["table"]);
                        self.reset_insertion_mode();
                        return Ok(Flow::Reprocess);
                    }
                    Ok(Flow::Done)
                }
                "style" | "script" => {
                    self.enter_text_element(token, tokenizer, false)?;
                    Ok(Flow::Done)
                }
                "input" => {
                    self.insert_element(name, attrs)?;
                    Ok(Flow::Done)
                }
                "form" => Ok(Flow::Done),
                _ => {
                    self.in_body_start(token, name, attrs, tokenizer)?;
                    Ok(Flow::Done)
                }
            },
            Token::EndTag { name } => match name.as_str() {
                "table" => {
                    if self.has_in_scope("table", Scope::Table) {
                        self.pop_until(&["table"]);
                        self.reset_insertion_mode();
                    }
                    Ok(Flow::Done)
                }
                "body" | "caption" | "col" | "colgroup" | "html" | "tbody" | "td" | "tfoot"
                | "th" | "thead" | "tr" | "template" => Ok(Flow::Done),
                _ => {
                    let _ = self.in_body_end(name)?;
                    Ok(Flow::Done)
                }
            },
        }
    }

    fn process_in_table_body(
        &mut self,
        token: &Token,
        tokenizer: &mut Tokenizer,
    ) -> Result<Flow, HtmlError> {
        match token {
            Token::StartTag {
                name,
                attributes: attrs,
                ..
            } => match name.as_str() {
                "tr" => {
                    self.clear_back_to(&["tbody", "tfoot", "thead", "html"]);
                    self.insert_element("tr", attrs)?;
                    self.mode = InsertionMode::InRow;
                    Ok(Flow::Done)
                }
                "th" | "td" => {
                    self.clear_back_to(&["tbody", "tfoot", "thead", "html"]);
                    self.insert_element("tr", &[])?;
                    self.mode = InsertionMode::InRow;
                    Ok(Flow::Reprocess)
                }
                "caption" | "col" | "colgroup" | "tbody" | "tfoot" | "thead" => {
                    let in_scope = self.has_in_scope("tbody", Scope::Table)
                        || self.has_in_scope("thead", Scope::Table)
                        || self.has_in_scope("tfoot", Scope::Table);
                    if in_scope {
                        self.clear_back_to(&["tbody", "tfoot", "thead", "html"]);
                        self.open.pop();
                        self.mode = InsertionMode::InTable;
                        return Ok(Flow::Reprocess);
                    }
                    Ok(Flow::Done)
                }
                _ => self.process_in_table(token, tokenizer),
            },
            Token::EndTag { name } => match name.as_str() {
                "tbody" | "tfoot" | "thead" => {
                    if self.has_in_scope(name, Scope::Table) {
                        self.clear_back_to(&["tbody", "tfoot", "thead", "html"]);
                        self.open.pop();
                        self.mode = InsertionMode::InTable;
                    }
                    Ok(Flow::Done)
                }
                "table" => {
                    let in_scope = self.has_in_scope("tbody", Scope::Table)
                        || self.has_in_scope("thead", Scope::Table)
                        || self.has_in_scope("tfoot", Scope::Table);
                    if in_scope {
                        self.clear_back_to(&["tbody", "tfoot", "thead", "html"]);
                        self.open.pop();
                        self.mode = InsertionMode::InTable;
                        return Ok(Flow::Reprocess);
                    }
                    Ok(Flow::Done)
                }
                _ => {
                    let _ = self.process_in_table(token, tokenizer)?;
                    Ok(Flow::Done)
                }
            },
            _ => self.process_in_table(token, tokenizer),
        }
    }

    fn process_in_row(
        &mut self,
        token: &Token,
        tokenizer: &mut Tokenizer,
    ) -> Result<Flow, HtmlError> {
        match token {
            Token::StartTag {
                name,
                attributes: attrs,
                ..
            } => match name.as_str() {
                "th" | "td" => {
                    self.clear_back_to(&["tr", "html"]);
                    self.insert_element(name, attrs)?;
                    self.mode = InsertionMode::InCell;
                    Ok(Flow::Done)
                }
                "caption" | "col" | "colgroup" | "tbody" | "tfoot" | "thead" | "tr" => {
                    if self.has_in_scope("tr", Scope::Table) {
                        self.clear_back_to(&["tr", "html"]);
                        self.open.pop();
                        self.mode = InsertionMode::InTableBody;
                        return Ok(Flow::Reprocess);
                    }
                    Ok(Flow::Done)
                }
                _ => self.process_in_table(token, tokenizer),
            },
            Token::EndTag { name } => match name.as_str() {
                "tr" => {
                    if self.has_in_scope("tr", Scope::Table) {
                        self.clear_back_to(&["tr", "html"]);
                        self.open.pop();
                        self.mode = InsertionMode::InTableBody;
                    }
                    Ok(Flow::Done)
                }
                "table" => {
                    if self.has_in_scope("tr", Scope::Table) {
                        self.clear_back_to(&["tr", "html"]);
                        self.open.pop();
                        self.mode = InsertionMode::InTableBody;
                        return Ok(Flow::Reprocess);
                    }
                    Ok(Flow::Done)
                }
                "tbody" | "tfoot" | "thead" => {
                    if self.has_in_scope(name, Scope::Table)
                        && self.has_in_scope("tr", Scope::Table)
                    {
                        self.clear_back_to(&["tr", "html"]);
                        self.open.pop();
                        self.mode = InsertionMode::InTableBody;
                        return Ok(Flow::Reprocess);
                    }
                    Ok(Flow::Done)
                }
                _ => {
                    let _ = self.process_in_table(token, tokenizer)?;
                    Ok(Flow::Done)
                }
            },
            _ => self.process_in_table(token, tokenizer),
        }
    }

    fn process_in_cell(
        &mut self,
        token: &Token,
        tokenizer: &mut Tokenizer,
    ) -> Result<Flow, HtmlError> {
        match token {
            Token::EndTag { name } if name == "td" || name == "th" => {
                if self.has_in_scope(name, Scope::Table) {
                    self.generate_implied_end_tags(None);
                    self.pop_until(&[name.as_str()]);
                    self.clear_back_to(&["tr", "html"]);
                    self.mode = InsertionMode::InRow;
                }
                Ok(Flow::Done)
            }
            Token::StartTag { name, .. }
                if matches!(
                    name.as_str(),
                    "caption"
                        | "col"
                        | "colgroup"
                        | "tbody"
                        | "td"
                        | "tfoot"
                        | "th"
                        | "thead"
                        | "tr"
                ) =>
            {
                if self.has_in_scope("td", Scope::Table) || self.has_in_scope("th", Scope::Table) {
                    self.close_cell();
                    return Ok(Flow::Reprocess);
                }
                Ok(Flow::Done)
            }
            Token::EndTag { name }
                if matches!(name.as_str(), "table" | "tbody" | "tfoot" | "thead" | "tr") =>
            {
                if self.has_in_scope(name, Scope::Table) {
                    self.close_cell();
                    return Ok(Flow::Reprocess);
                }
                Ok(Flow::Done)
            }
            _ => self.process_in_body(token, tokenizer),
        }
    }

    fn process_in_caption(
        &mut self,
        token: &Token,
        tokenizer: &mut Tokenizer,
    ) -> Result<Flow, HtmlError> {
        match token {
            Token::EndTag { name } if name == "caption" => {
                if self.has_in_scope("caption", Scope::Table) {
                    self.generate_implied_end_tags(None);
                    self.pop_until(&["caption"]);
                    self.mode = InsertionMode::InTable;
                }
                Ok(Flow::Done)
            }
            Token::StartTag { name, .. }
                if matches!(
                    name.as_str(),
                    "caption"
                        | "col"
                        | "colgroup"
                        | "tbody"
                        | "td"
                        | "tfoot"
                        | "th"
                        | "thead"
                        | "tr"
                ) =>
            {
                if self.has_in_scope("caption", Scope::Table) {
                    self.generate_implied_end_tags(None);
                    self.pop_until(&["caption"]);
                    self.mode = InsertionMode::InTable;
                    return Ok(Flow::Reprocess);
                }
                Ok(Flow::Done)
            }
            Token::EndTag { name } if name == "table" => {
                if self.has_in_scope("caption", Scope::Table) {
                    self.generate_implied_end_tags(None);
                    self.pop_until(&["caption"]);
                    self.mode = InsertionMode::InTable;
                    return Ok(Flow::Reprocess);
                }
                Ok(Flow::Done)
            }
            Token::EndTag { name }
                if matches!(
                    name.as_str(),
                    "body"
                        | "col"
                        | "colgroup"
                        | "html"
                        | "tbody"
                        | "td"
                        | "tfoot"
                        | "th"
                        | "thead"
                        | "tr"
                ) =>
            {
                Ok(Flow::Done)
            }
            _ => self.process_in_body(token, tokenizer),
        }
    }

    fn process_in_column_group(
        &mut self,
        token: &Token,
        tokenizer: &mut Tokenizer,
    ) -> Result<Flow, HtmlError> {
        match token {
            Token::Characters(text) if is_all_whitespace(text) => {
                self.insert_text(text)?;
                return Ok(Flow::Done);
            }
            Token::Comment(text) => {
                let parent = self.current_or_root();
                self.insert_comment(parent, text)?;
                return Ok(Flow::Done);
            }
            Token::Doctype { .. } => return Ok(Flow::Done),
            Token::StartTag {
                name,
                attributes: attrs,
                ..
            } => match name.as_str() {
                "html" => return self.process_in_body(token, tokenizer),
                "col" => {
                    self.insert_element("col", attrs)?;
                    return Ok(Flow::Done);
                }
                _ => {}
            },
            Token::EndTag { name } if name == "colgroup" => {
                if self.current_is("colgroup") {
                    self.open.pop();
                    self.mode = InsertionMode::InTable;
                }
                return Ok(Flow::Done);
            }
            Token::EndTag { name } if name == "col" => return Ok(Flow::Done),
            _ => {}
        }
        if self.current_is("colgroup") {
            self.open.pop();
            self.mode = InsertionMode::InTable;
            return Ok(Flow::Reprocess);
        }
        // Not in a colgroup (malformed input): ignore the token.
        Ok(Flow::Done)
    }

    fn process_after_body(
        &mut self,
        token: &Token,
        tokenizer: &mut Tokenizer,
    ) -> Result<Flow, HtmlError> {
        match token {
            Token::Characters(text) if is_all_whitespace(text) => {
                self.process_in_body(token, tokenizer)
            }
            Token::Comment(text) => {
                let parent = self
                    .open
                    .first()
                    .copied()
                    .unwrap_or_else(|| self.doc.root());
                self.insert_comment(parent, text)?;
                Ok(Flow::Done)
            }
            Token::Doctype { .. } => Ok(Flow::Done),
            Token::StartTag { name, .. } if name == "html" => {
                self.process_in_body(token, tokenizer)
            }
            Token::EndTag { name } if name == "html" => {
                self.mode = InsertionMode::AfterAfterBody;
                Ok(Flow::Done)
            }
            _ => {
                self.mode = InsertionMode::InBody;
                Ok(Flow::Reprocess)
            }
        }
    }

    fn process_after_after_body(
        &mut self,
        token: &Token,
        tokenizer: &mut Tokenizer,
    ) -> Result<Flow, HtmlError> {
        match token {
            Token::Comment(text) => {
                self.insert_comment(self.doc.root(), text)?;
                Ok(Flow::Done)
            }
            Token::Doctype { .. } => Ok(Flow::Done),
            Token::Characters(text) if is_all_whitespace(text) => {
                self.process_in_body(token, tokenizer)
            }
            Token::StartTag { name, .. } if name == "html" => {
                self.process_in_body(token, tokenizer)
            }
            _ => {
                self.mode = InsertionMode::InBody;
                Ok(Flow::Reprocess)
            }
        }
    }

    // ------------------------------------------------------------- finish

    fn child_element_named(&self, parent: NodeId, name: &str) -> Option<NodeId> {
        let node = self.doc.node(parent).ok()?;
        node.children().iter().copied().find(|&child| {
            self.doc
                .tag_name(child)
                .ok()
                .is_some_and(|child_name| child_name == name)
        })
    }

    fn finish_create_element(
        &mut self,
        parent: NodeId,
        name: &str,
        depth: u32,
    ) -> Result<NodeId, HtmlError> {
        self.ensure_depth(depth)?;
        let id = self.create_element_node(name, &[])?;
        self.doc.append_child(parent, id)?;
        Ok(id)
    }

    pub(crate) fn finish(&mut self) -> Result<(), HtmlError> {
        if self.finished {
            return Ok(());
        }
        self.finished = true;

        let html = match self.doc.document_element() {
            Some(id) => id,
            None => {
                self.open.clear();

                self.finish_create_element(self.doc.root(), "html", 1)?
            }
        };

        if self.child_element_named(html, "head").is_none() {
            self.ensure_depth(2)?;
            let head = self.create_element_node("head", &[])?;
            let first = self.doc.node(html)?.first_child();
            self.doc.insert_before(html, head, first)?;
            self.head = Some(head);
        }
        let body = match self.child_element_named(html, "body") {
            Some(id) => id,
            None => {
                self.ensure_depth(2)?;
                let id = self.create_element_node("body", &[])?;
                self.doc.append_child(html, id)?;
                id
            }
        };

        self.open.clear();
        self.open.push(html);
        self.open.push(body);
        self.mode = InsertionMode::AfterAfterBody;

        self.doc.set_lifecycle(DocumentLifecycle::Interactive)?;
        self.doc.set_lifecycle(DocumentLifecycle::Complete)?;
        Ok(())
    }
}
