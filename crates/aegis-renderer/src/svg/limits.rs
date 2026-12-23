//! Limits on the memory that drawing takes.

use resvg::tiny_skia::Transform;
use resvg::usvg::{ClipPath, Group, Mask, Node, Paint, Path, Pattern};

/// Stack for work on a drawing with the nesting that `complexity` allows. Unused
/// parts of it take no memory.
const STACK_BYTES: usize = 128 * 1024 * 1024;
/// Pixels of all temporary layers and pattern tiles of a drawing together.
const MAX_LAYER_PIXELS: f64 = 128.0 * 1024.0 * 1024.0;
/// What visiting a node costs in terms of layer pixels, as patterns can be used
/// many times.
const NODE_PIXELS: f64 = 64.0;
/// Filtered layers can be this many times larger than the whole drawing.
const MAX_FILTER_SCALE: f64 = 25.0;

/// Run recursive work on a stack that is large enough for it. Returns `None` if
/// there is no thread for it or it panics.
pub(super) fn with_large_stack<T: Send>(work: impl FnOnce() -> T + Send) -> Option<T> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("svg".to_owned())
            .stack_size(STACK_BYTES)
            .spawn_scoped(scope, work)
            .ok()?
            .join()
            .ok()
    })
}

/// Whether drawing `root` on `pixels` pixels stays within the memory limit.
pub(super) fn fits_in_memory(root: &Group, transform: Transform, pixels: u64) -> bool {
    let canvas = pixels as f64;
    let mut budget = Budget {
        left: MAX_LAYER_PIXELS,
        filtered: canvas * MAX_FILTER_SCALE,
    };
    budget.children(root, transform, canvas).is_some()
}

/// The methods follow the way `resvg` draws and return `None` once nothing is
/// left.
struct Budget {
    /// Layer pixels that are left.
    left: f64,
    /// Pixels of the largest possible layer with filters.
    filtered: f64,
}

impl Budget {
    fn spend(&mut self, pixels: f64) -> Option<()> {
        self.left -= pixels;
        // Also false if it is not a number.
        (self.left >= 0.0).then_some(())
    }

    fn children(&mut self, group: &Group, transform: Transform, canvas: f64) -> Option<()> {
        for node in group.children() {
            self.spend(NODE_PIXELS)?;
            match node {
                Node::Group(group) => self.group(node, group, transform, canvas)?,
                Node::Path(path) => self.path(path, transform)?,
                // Neither is drawn.
                Node::Image(_) | Node::Text(_) => {}
            }
        }
        Some(())
    }

    fn group(
        &mut self,
        node: &Node,
        group: &Group,
        transform: Transform,
        canvas: f64,
    ) -> Option<()> {
        let transform = transform.pre_concat(group.transform());
        if !group.should_isolate() {
            return self.children(group, transform, canvas);
        }
        let steps: usize = group
            .filters()
            .iter()
            .map(|filter| filter.nodes().len())
            .sum();
        let largest = if steps > 0 {
            self.filtered
        } else {
            canvas
        };
        let (scale_x, scale_y) = transform.get_scale();
        let layer = group.layer_bounding_box().map_or(0.0, |bounds| {
            // Without filters the layer also covers the margins of what is turned.
            let turned = bounds.transform(transform).map_or(0.0, |bounds| {
                (f64::from(bounds.width()) + 4.0) * (f64::from(bounds.height()) + 4.0)
            });
            let width = f64::from(bounds.width()) * f64::from(scale_x) + 1.0;
            let height = f64::from(bounds.height()) * f64::from(scale_y) + 1.0;
            turned.max(width * height)
        });
        let layer = layer.min(largest);
        self.spend(layer * (steps + 1) as f64)?;
        self.children(group, transform, layer)?;
        if let Some(clip_path) = group.clip_path() {
            self.clip_path(clip_path, transform, layer)?;
        }
        if let Some(mask) = group.mask() {
            self.mask(mask, transform, layer)?;
        }
        if steps > 0 {
            // Contents of `feImage`, which are not accessible in another way.
            let mut result = Some(());
            node.subroots(|root| {
                result = result.and_then(|()| self.children(root, transform, layer));
            });
            result?;
        }
        Some(())
    }

    fn clip_path(&mut self, clip_path: &ClipPath, transform: Transform, layer: f64) -> Option<()> {
        self.spend(layer)?;
        let inner = transform.pre_concat(clip_path.transform());
        self.clip_children(clip_path.root(), inner, layer)?;
        clip_path
            .clip_path()
            .map_or(Some(()), |next| self.clip_path(next, transform, layer))
    }

    /// Clipped parts of a clip path get a layer of the full size.
    fn clip_children(&mut self, group: &Group, transform: Transform, layer: f64) -> Option<()> {
        for node in group.children() {
            self.spend(NODE_PIXELS)?;
            if let Node::Group(group) = node {
                let transform = transform.pre_concat(group.transform());
                if let Some(clip_path) = group.clip_path() {
                    self.spend(layer)?;
                    self.clip_path(clip_path, transform, layer)?;
                }
                self.clip_children(group, transform, layer)?;
            }
        }
        Some(())
    }

    fn mask(&mut self, mask: &Mask, transform: Transform, layer: f64) -> Option<()> {
        self.spend(2.0 * layer)?;
        self.children(mask.root(), transform, layer)?;
        mask.mask()
            .map_or(Some(()), |next| self.mask(next, transform, layer))
    }

    fn path(&mut self, path: &Path, transform: Transform) -> Option<()> {
        let fill = path.fill().map(|fill| fill.paint());
        let stroke = path.stroke().map(|stroke| stroke.paint());
        for paint in [fill, stroke].into_iter().flatten() {
            if let Paint::Pattern(pattern) = paint {
                self.pattern(pattern, transform)?;
            }
        }
        Some(())
    }

    fn pattern(&mut self, pattern: &Pattern, transform: Transform) -> Option<()> {
        let (scale_x, scale_y) = transform.pre_concat(pattern.transform()).get_scale();
        let rect = pattern.rect();
        let width = f64::from(rect.width()) * f64::from(scale_x);
        let height = f64::from(rect.height()) * f64::from(scale_y);
        let tile = (width + 1.0) * (height + 1.0);
        self.spend(tile)?;
        let scale = Transform::from_scale(scale_x, scale_y);
        self.children(pattern.root(), scale, tile)
    }
}
