/// Resource limits applied during layout. Exceeding a limit returns an error
/// instead of allowing untrusted documents to exhaust the renderer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayoutLimits {
    pub max_boxes: usize,
    pub max_depth: usize,
    pub max_text_fragments: usize,
    pub max_inline_items: usize,
}

impl Default for LayoutLimits {
    fn default() -> Self {
        Self {
            max_boxes: 250_000,
            max_depth: 512,
            max_text_fragments: 1_000_000,
            max_inline_items: 1_000_000,
        }
    }
}
