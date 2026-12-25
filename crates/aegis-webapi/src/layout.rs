//! What scripts can find out about how the page looks.

use aegis_core::{Point, Rect, Size};
use aegis_dom::{Document, NodeId};
use aegis_js::HostValue;

/// Host hook that knows the styles and places of elements.
///
/// Scripts change the document and ask right after that, so the host has to bring
/// everything up to date in between. It must not run scripts meanwhile.
pub trait PageLayout {
    /// Compute styles and places again if the document changed.
    fn update(&mut self, document: &mut Document);

    /// Changes whenever elements can be in other places than before.
    fn version(&self) -> u64;

    /// The part of the page that is visible at once.
    fn viewport(&self) -> Size;

    /// How far the page is scrolled.
    fn page_scroll(&self) -> Point;

    fn scroll_page(&mut self, x: f32, y: f32);

    /// Scroll the content of an element, if it can be scrolled.
    fn scroll_element(&mut self, node: NodeId, x: f32, y: f32);

    /// `None` for an element that the page does not show.
    fn element_box(&self, node: NodeId) -> Option<ElementBox>;

    /// The part of an element that is left by the elements around it that cut off
    /// their content, up to `container` or the whole page. It can have no width
    /// or height. In CSS pixels of the viewport.
    fn visible_area(&self, node: NodeId, container: Option<NodeId>) -> Option<Rect>;

    /// The elements at a point of the viewport, starting with the topmost one.
    fn elements_at(&mut self, document: &mut Document, x: f32, y: f32) -> Vec<NodeId>;

    /// The value of a CSS property. `None` for one that is not known, and for
    /// elements outside of the page.
    fn style_value(&self, node: NodeId, pseudo: Option<&str>, property: &str) -> Option<String>;
}

/// Where an element is, in CSS pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ElementBox {
    /// With padding and border, where the element is on the page if nothing is
    /// scrolled.
    pub place: Rect,
    /// The same in the viewport, for each line that an inline element is on.
    pub areas: Vec<Rect>,
    /// Width of the border at the left and top.
    pub border: Point,
    /// Size without border. Inline elements have none.
    pub client: Size,
    /// Width of the padding at the left and top.
    pub padding: Point,
    /// Size of the content. Inline elements have none.
    pub content: Size,
    pub scroll: Point,
    /// Size of everything that can be scrolled to.
    pub scroll_size: Size,
}

impl ElementBox {
    /// All numbers in the order in which `layout.js` reads them.
    pub(crate) fn to_value(&self) -> HostValue {
        let numbers = [
            self.place.x,
            self.place.y,
            self.place.width,
            self.place.height,
            self.border.x,
            self.border.y,
            self.client.width,
            self.client.height,
            self.padding.x,
            self.padding.y,
            self.content.width,
            self.content.height,
            self.scroll.x,
            self.scroll.y,
            self.scroll_size.width,
            self.scroll_size.height,
        ];
        let areas = self.areas.iter().flat_map(|&area| rect_numbers(area));
        HostValue::List(
            numbers
                .into_iter()
                .chain(areas)
                .map(|number| f64::from(number).into())
                .collect(),
        )
    }
}

fn rect_numbers(rect: Rect) -> [f32; 4] {
    [rect.x, rect.y, rect.width, rect.height]
}

pub(crate) fn rect_value(rect: Rect) -> HostValue {
    let numbers = rect_numbers(rect).map(|number| f64::from(number).into());
    HostValue::List(numbers.into())
}
