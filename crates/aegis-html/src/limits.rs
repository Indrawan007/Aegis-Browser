/// Resource limits enforced by [`crate::HtmlParser`].
///
/// Limits are checked before allocating a DOM node, so malformed or hostile
/// input cannot grow the document beyond the configured bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParserLimits {
    /// Maximum number of live DOM nodes, including the document node.
    pub max_nodes: u64,
    /// Maximum element nesting depth. The root `html` element is depth 1.
    pub max_depth: u32,
}

impl Default for ParserLimits {
    fn default() -> Self {
        Self {
            max_nodes: 500_000,
            max_depth: 512,
        }
    }
}
