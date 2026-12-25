//! Table layout: the cell grid, automatic column widths, row heights, and
//! collapsed borders.

use std::collections::HashMap;
use std::ops::Range;

use aegis_core::{Point, Rect};
use aegis_dom::{NodeId, NodeKind};
use aegis_style::{
    BorderCollapse, BorderSpacing, BorderStyle, BoxSizing, ComputedStyle, Display, Position, Size,
    VerticalAlign,
};

use super::widths::ContentWidths;
use super::{
    Builder, ContainingBlock, ResolvedEdges, Source, finite_extent, finite_nonneg, is_blank,
    limit_width, resolve_edges, resolve_size_height,
};
use crate::error::LayoutError;
use crate::geometry::Edges;
use crate::tree::{BorderSource, BoxKind, LayoutBoxId, Side};

/// Largest `colspan`, as in HTML, and the largest number of columns.
const MAX_COLUMNS: usize = 1000;
/// Largest `rowspan`, as in HTML.
const MAX_ROW_SPAN: usize = 65_534;
/// Above this number of grid slots, collapsing borders are drawn as separate
/// ones, without looking up neighboring cells.
const MAX_COLLAPSED_SLOTS: usize = 1_000_000;

/// Contents of a table, arranged into a grid.
#[derive(Debug)]
pub(super) struct Table {
    pub(super) captions: Vec<NodeId>,
    groups: Vec<RowGroup>,
    rows: Vec<Row>,
    cells: Vec<Cell>,
    /// The `<col>` or `<colgroup>` of each column.
    column_elements: Vec<Option<NodeId>>,
    out_of_flow: Vec<NodeId>,
    column_count: usize,
    spacing: BorderSpacing,
}

#[derive(Debug)]
struct RowGroup {
    node: Option<NodeId>,
    rows: Range<usize>,
}

#[derive(Debug)]
struct Row {
    node: Option<NodeId>,
    group: Option<NodeId>,
}

#[derive(Debug)]
struct Cell {
    content: CellContent,
    row: usize,
    column: usize,
    row_span: usize,
    column_span: usize,
    /// Set if borders collapse.
    borders: Option<[CollapsedBorder; 4]>,
}

#[derive(Debug)]
enum CellContent {
    Element(NodeId),
    /// Misplaced children of `parent`, which form a cell of their own.
    Anonymous {
        parent: NodeId,
        children: Vec<NodeId>,
    },
}

/// The border that won a collapsed edge.
#[derive(Clone, Copy, Debug)]
struct CollapsedBorder {
    width: f32,
    style: BorderStyle,
    source: BorderSource,
}

/// Width requirements of a column.
#[derive(Clone, Copy, Debug, Default)]
struct Column {
    min: f32,
    max: f32,
    fixed: Option<f32>,
    percent: Option<f32>,
}

/// A cell that was laid out with its top at zero.
struct PlacedCell {
    id: LayoutBoxId,
    edges: ResolvedEdges,
    width: f32,
    /// Height of the content with padding and border.
    height: f32,
    /// Height that the cell asks for, at least.
    min_height: f32,
    baseline: f32,
    align: VerticalAlign,
    /// Number of elements that were left out of the flow before the cell.
    first_left_out: usize,
}

impl Table {
    fn is_empty(&self) -> bool {
        self.cells.is_empty() && self.rows.is_empty()
    }

    /// Horizontal space around and between the columns.
    fn column_gaps(&self) -> f32 {
        if self.column_count == 0 {
            0.0
        } else {
            self.spacing.horizontal * (self.column_count + 1) as f32
        }
    }

    /// Put the first column on the right. Columns count from the left.
    fn mirror_columns(&mut self) {
        for cell in &mut self.cells {
            cell.column = self.column_count - cell.column - cell.column_span;
        }
        self.column_elements.resize(self.column_count, None);
        self.column_elements.reverse();
    }
}

impl Builder<'_> {
    /// Collect rows and cells. Header groups come first, footer groups last.
    pub(super) fn build_table(
        &self,
        element: NodeId,
        style: &ComputedStyle,
    ) -> Result<Table, LayoutError> {
        let collapse = style.border_collapse == BorderCollapse::Collapse;
        let mut table = Table {
            captions: Vec::new(),
            groups: Vec::new(),
            rows: Vec::new(),
            cells: Vec::new(),
            column_elements: Vec::new(),
            out_of_flow: Vec::new(),
            column_count: 0,
            spacing: if collapse {
                BorderSpacing::default()
            } else {
                style.border_spacing
            },
        };

        // Row groups with their place in the table: headers, bodies, footers.
        let mut groups: Vec<(u8, Option<NodeId>, Vec<NodeId>)> = Vec::new();
        // Rows and misplaced content directly inside the table.
        let mut loose: Vec<NodeId> = Vec::new();
        for &child in self.document.node(element)?.children() {
            let Some(display) = self.table_child_display(child, &mut table.out_of_flow)? else {
                continue;
            };
            let place = match display {
                Display::TableCaption => {
                    table.captions.push(child);
                    continue;
                }
                Display::TableColumn | Display::TableColumnGroup => {
                    self.collect_columns(child, display, &mut table.column_elements)?;
                    continue;
                }
                Display::TableHeaderGroup => 0,
                Display::TableRowGroup => 1,
                Display::TableFooterGroup => 2,
                _ => {
                    loose.push(child);
                    continue;
                }
            };
            if !loose.is_empty() {
                groups.push((1, None, std::mem::take(&mut loose)));
            }
            groups.push((
                place,
                Some(child),
                self.document.node(child)?.children().to_vec(),
            ));
        }
        if !loose.is_empty() {
            groups.push((1, None, loose));
        }
        groups.sort_by_key(|(place, ..)| *place);

        for (_, node, children) in groups {
            let start = table.rows.len();
            let rows = self.collect_rows(node.unwrap_or(element), &children, &mut table)?;
            let end = start + rows.len();
            let mut busy_until: Vec<usize> = Vec::new();
            for (index, (row_node, cells)) in rows.into_iter().enumerate() {
                let row = start + index;
                table.rows.push(Row {
                    node: row_node,
                    group: node,
                });
                let mut column = 0;
                for content in cells {
                    while busy_until.get(column).is_some_and(|&until| until > row) {
                        column += 1;
                    }
                    // Cells past the limit share the last column.
                    column = column.min(MAX_COLUMNS - 1);
                    let column_span = self
                        .span(&content, "colspan")
                        .unwrap_or(1)
                        .clamp(1, MAX_COLUMNS - column);
                    let row_span = match self.span(&content, "rowspan") {
                        Some(0) => end - row,
                        Some(span) => span.min(MAX_ROW_SPAN).min(end - row),
                        None => 1,
                    };
                    let next = column + column_span;
                    if busy_until.len() < next {
                        busy_until.resize(next, 0);
                    }
                    for until in &mut busy_until[column..next] {
                        *until = (*until).max(row + row_span);
                    }
                    table.cells.push(Cell {
                        content,
                        row,
                        column,
                        row_span,
                        column_span,
                        borders: None,
                    });
                    column = next;
                }
            }
            table.column_count = table.column_count.max(busy_until.len());
            table.groups.push(RowGroup {
                node,
                rows: start..end,
            });
        }
        if !table.rows.is_empty() {
            table.column_count = table
                .column_count
                .max(table.column_elements.len().min(MAX_COLUMNS));
        }
        if style.direction.is_rtl() {
            table.mirror_columns();
        }
        if collapse {
            self.collapse_borders(element, &mut table)?;
        }
        Ok(table)
    }

    /// The display type of a child that takes part in the table's grid. Bare
    /// text counts as inline content.
    fn table_child_display(
        &self,
        child: NodeId,
        out_of_flow: &mut Vec<NodeId>,
    ) -> Result<Option<Display>, LayoutError> {
        Ok(match self.document.node(child)?.kind() {
            NodeKind::Text(text) if !is_blank(text) => Some(Display::Inline),
            NodeKind::Element(_) => {
                let style = self.element_style(child)?;
                if style.display == Display::None {
                    None
                } else if matches!(style.position, Position::Absolute | Position::Fixed) {
                    out_of_flow.push(child);
                    None
                } else {
                    Some(style.display)
                }
            }
            _ => None,
        })
    }

    fn collect_columns(
        &self,
        element: NodeId,
        display: Display,
        out: &mut Vec<Option<NodeId>>,
    ) -> Result<(), LayoutError> {
        if display == Display::TableColumnGroup {
            let mut has_columns = false;
            for &child in self.document.node(element)?.children() {
                if self
                    .styles
                    .get(child)
                    .is_some_and(|style| style.display == Display::TableColumn)
                {
                    has_columns = true;
                    self.collect_columns(child, Display::TableColumn, out)?;
                }
            }
            if has_columns {
                return Ok(());
            }
        }
        let span = self.integer_attribute(element, "span").unwrap_or(1).max(1);
        let span = span.min(MAX_COLUMNS.saturating_sub(out.len()));
        out.extend(std::iter::repeat_n(Some(element), span));
        Ok(())
    }

    /// Split the children of a row group into rows of cells.
    #[allow(clippy::type_complexity)]
    fn collect_rows(
        &self,
        parent: NodeId,
        children: &[NodeId],
        table: &mut Table,
    ) -> Result<Vec<(Option<NodeId>, Vec<CellContent>)>, LayoutError> {
        let mut rows = Vec::new();
        // Children that are not rows form anonymous rows.
        let mut loose: Vec<NodeId> = Vec::new();
        for &child in children {
            let Some(display) = self.table_child_display(child, &mut table.out_of_flow)? else {
                continue;
            };
            if display == Display::TableRow {
                if !loose.is_empty() {
                    let cells = self.collect_cells(parent, &std::mem::take(&mut loose), table)?;
                    rows.push((None, cells));
                }
                let children = self.document.node(child)?.children();
                rows.push((Some(child), self.collect_cells(child, children, table)?));
            } else {
                loose.push(child);
            }
        }
        if !loose.is_empty() {
            rows.push((None, self.collect_cells(parent, &loose, table)?));
        }
        Ok(rows)
    }

    fn collect_cells(
        &self,
        parent: NodeId,
        children: &[NodeId],
        table: &mut Table,
    ) -> Result<Vec<CellContent>, LayoutError> {
        let mut cells = Vec::new();
        let mut loose: Vec<NodeId> = Vec::new();
        for &child in children {
            let display = self.table_child_display(child, &mut table.out_of_flow)?;
            match display {
                Some(Display::TableCell) => {
                    if !loose.is_empty() {
                        cells.push(CellContent::Anonymous {
                            parent,
                            children: std::mem::take(&mut loose),
                        });
                    }
                    cells.push(CellContent::Element(child));
                }
                Some(_) => loose.push(child),
                // Spaces matter between words.
                None if !loose.is_empty()
                    && matches!(self.document.node(child)?.kind(), NodeKind::Text(_)) =>
                {
                    loose.push(child);
                }
                None => {}
            }
        }
        if !loose.is_empty() {
            cells.push(CellContent::Anonymous {
                parent,
                children: loose,
            });
        }
        Ok(cells)
    }

    fn span(&self, content: &CellContent, name: &str) -> Option<usize> {
        match content {
            CellContent::Element(node) => self.integer_attribute(*node, name),
            CellContent::Anonymous { .. } => None,
        }
    }

    fn integer_attribute(&self, element: NodeId, name: &str) -> Option<usize> {
        let value = self.document.attribute(element, name).ok()??.trim_start();
        let end = value
            .find(|ch: char| !ch.is_ascii_digit())
            .unwrap_or(value.len());
        value[..end].parse().ok()
    }

    // -------------------------------------------------------------- borders

    fn collapse_borders(&self, element: NodeId, table: &mut Table) -> Result<(), LayoutError> {
        let slot_count: usize = table
            .cells
            .iter()
            .map(|cell| cell.row_span.saturating_mul(cell.column_span))
            .fold(0, usize::saturating_add);
        if slot_count > MAX_COLLAPSED_SLOTS {
            return Ok(());
        }
        let mut slots: HashMap<(usize, usize), NodeId> = HashMap::with_capacity(slot_count);
        for cell in &table.cells {
            if let CellContent::Element(node) = cell.content {
                for row in cell.row..cell.row + cell.row_span {
                    for column in cell.column..cell.column + cell.column_span {
                        slots.insert((row, column), node);
                    }
                }
            }
        }

        let mut resolved = Vec::with_capacity(table.cells.len());
        for cell in &table.cells {
            let CellContent::Element(node) = cell.content else {
                resolved.push(None);
                continue;
            };
            let row_end = cell.row + cell.row_span;
            let column_end = cell.column + cell.column_span;
            let row_node = |row: usize| table.rows.get(row).and_then(|row| row.node);
            let group_node = |row: usize| table.rows.get(row).and_then(|row| row.group);
            let none = CollapsedBorder {
                width: 0.0,
                style: BorderStyle::None,
                source: BorderSource {
                    node,
                    side: Side::Top,
                },
            };
            let resolve = |candidates: &[(Option<NodeId>, Side)]| {
                let mut best = none;
                for &(candidate, side) in candidates {
                    if let Some(border) = candidate.and_then(|node| self.border_of(node, side))
                        && border_beats(&border, &best)
                    {
                        best = border;
                    }
                }
                best
            };

            // An edge between two cells belongs to the upper or left one.
            let outer = |side: Side, row: usize| {
                resolve(&[
                    (Some(node), side),
                    (row_node(row), side),
                    (group_node(row), side),
                    (Some(element), side),
                ])
            };
            let top = if cell.row == 0 {
                outer(Side::Top, 0)
            } else if (cell.column..column_end).all(|c| slots.contains_key(&(cell.row - 1, c))) {
                none
            } else {
                resolve(&[(Some(node), Side::Top), (row_node(cell.row), Side::Top)])
            };
            let left = if cell.column == 0 {
                outer(Side::Left, cell.row)
            } else if (cell.row..row_end).all(|r| slots.contains_key(&(r, cell.column - 1))) {
                none
            } else {
                resolve(&[(Some(node), Side::Left)])
            };
            let right = if column_end >= table.column_count {
                outer(Side::Right, cell.row)
            } else {
                let mut candidates = vec![(Some(node), Side::Right)];
                candidates.extend(
                    (cell.row..row_end)
                        .map(|row| (slots.get(&(row, column_end)).copied(), Side::Left)),
                );
                resolve(&candidates)
            };
            let bottom = if row_end >= table.rows.len() {
                outer(Side::Bottom, row_end - 1)
            } else {
                let mut candidates = vec![(Some(node), Side::Bottom)];
                candidates.extend(
                    (cell.column..column_end)
                        .map(|column| (slots.get(&(row_end, column)).copied(), Side::Top)),
                );
                candidates.push((row_node(row_end - 1), Side::Bottom));
                candidates.push((row_node(row_end), Side::Top));
                if group_node(row_end - 1) != group_node(row_end) {
                    candidates.push((group_node(row_end - 1), Side::Bottom));
                    candidates.push((group_node(row_end), Side::Top));
                }
                resolve(&candidates)
            };
            resolved.push(Some([top, right, bottom, left]));
        }
        for (cell, borders) in table.cells.iter_mut().zip(resolved) {
            cell.borders = borders;
        }
        Ok(())
    }

    fn border_of(&self, node: NodeId, side: Side) -> Option<CollapsedBorder> {
        let style = self.styles.get(node)?;
        let (width, border_style) = match side {
            Side::Top => (style.border_top_width, style.border_top_style),
            Side::Right => (style.border_right_width, style.border_right_style),
            Side::Bottom => (style.border_bottom_width, style.border_bottom_style),
            Side::Left => (style.border_left_width, style.border_left_style),
        };
        Some(CollapsedBorder {
            width: finite_nonneg(width),
            style: border_style,
            source: BorderSource { node, side },
        })
    }

    fn cell_edges(&self, cell: &Cell, width_basis: f32) -> Result<ResolvedEdges, LayoutError> {
        let CellContent::Element(node) = cell.content else {
            return Ok(ResolvedEdges {
                margin: Edges::default(),
                border: Edges::default(),
                padding: Edges::default(),
            });
        };
        let mut edges = resolve_edges(&self.element_style(node)?, width_basis);
        edges.margin = Edges::default();
        if let Some([top, right, bottom, left]) = cell.borders {
            edges.border = Edges::new(top.width, right.width, bottom.width, left.width);
        }
        Ok(edges)
    }

    // -------------------------------------------------------- column widths

    /// Narrowest and preferred content width of a table.
    pub(super) fn table_content_widths(
        &mut self,
        table: &Table,
        depth: usize,
    ) -> Result<ContentWidths, LayoutError> {
        let columns = self.measure_columns(table, depth)?;
        let mut min: f32 = columns.iter().map(|column| column.min).sum();
        let mut max: f32 = columns.iter().map(|column| column.max).sum();
        // A percentage column asks for a table of which it is that share.
        let mut other_max = 0.0;
        let mut percent_left = 100.0;
        for column in &columns {
            match column.percent {
                Some(percent) if percent > 0.0 => {
                    max = max.max(column.max * 100.0 / percent);
                    percent_left -= percent;
                }
                _ => other_max += column.max,
            }
        }
        if percent_left > 0.0 && percent_left < 100.0 {
            max = max.max(other_max * 100.0 / percent_left);
        }
        min += table.column_gaps();
        max += table.column_gaps();
        for &caption in &table.captions {
            let caption = self.outer_widths(caption, depth + 1)?;
            min = min.max(caption.min);
            max = max.max(caption.min);
        }
        Ok(ContentWidths {
            min: finite_nonneg(min),
            max: finite_nonneg(max.max(min)),
        })
    }

    fn measure_columns(&mut self, table: &Table, depth: usize) -> Result<Vec<Column>, LayoutError> {
        if depth > self.limits.max_depth {
            return Err(LayoutError::LimitExceeded("table depth"));
        }
        let mut columns = vec![Column::default(); table.column_count];
        for (column, element) in columns.iter_mut().zip(&table.column_elements) {
            let &Some(element) = element else {
                continue;
            };
            let style = self.element_style(element)?;
            match style.width {
                Size::Px(width) => column.fixed = Some(finite_extent(width)),
                Size::Percent(percent) => column.percent = Some(percent),
                Size::Auto | Size::Calc(_) | Size::Content(_) => {}
            }
            if let Size::Px(width) = style.min_width {
                column.min = finite_extent(width);
            }
        }

        let mut spanning = Vec::new();
        for (index, cell) in table.cells.iter().enumerate() {
            let needs = self.measure_cell(cell, depth + 1)?;
            if cell.column_span > 1 {
                spanning.push((index, needs));
                continue;
            }
            let column = &mut columns[cell.column];
            column.min = column.min.max(needs.min);
            column.max = column.max.max(needs.max);
            column.fixed = max_option(column.fixed, needs.fixed);
            column.percent = max_option(column.percent, needs.percent);
        }
        for column in &mut columns {
            // A fixed width replaces the preferred width of the other cells.
            column.max = column.fixed.unwrap_or(column.max).max(column.min);
        }

        spanning.sort_by_key(|&(index, _)| table.cells[index].column_span);
        for (index, needs) in spanning {
            let cell = &table.cells[index];
            let columns = &mut columns[cell.column..cell.column + cell.column_span];
            let gaps = table.spacing.horizontal * (cell.column_span - 1) as f32;
            if let Some(percent) = needs.percent {
                let taken: f32 = columns.iter().filter_map(|column| column.percent).sum();
                let free = columns
                    .iter()
                    .filter(|column| column.percent.is_none())
                    .count();
                if free > 0 && percent > taken {
                    let share = (percent - taken) / free as f32;
                    for column in columns.iter_mut() {
                        column.percent.get_or_insert(share);
                    }
                }
            }
            let min: f32 = columns.iter().map(|column| column.min).sum();
            widen(columns, needs.min - gaps - min, |column| &mut column.min);
            let max: f32 = columns.iter().map(|column| column.max).sum();
            let wanted = needs.fixed.unwrap_or(needs.max);
            widen(columns, wanted - gaps - max, |column| &mut column.max);
            for column in columns.iter_mut() {
                column.max = column.max.max(column.min);
            }
        }

        // Percentages beyond 100% in total are ignored.
        let mut percent_left = 100.0_f32;
        for column in &mut columns {
            if let Some(percent) = &mut column.percent {
                *percent = percent.min(percent_left).max(0.0);
                percent_left -= *percent;
            }
        }
        Ok(columns)
    }

    /// Requirements of one cell, including its padding and border.
    fn measure_cell(&mut self, cell: &Cell, depth: usize) -> Result<Column, LayoutError> {
        let edges = self.cell_edges(cell, 0.0)?;
        let extra = edges.border.horizontal() + edges.padding.horizontal();
        let (content, style) = match &cell.content {
            CellContent::Element(node) => (
                self.content_widths(*node, depth)?,
                Some(self.element_style(*node)?),
            ),
            CellContent::Anonymous { parent, children } => {
                (self.flow_widths(*parent, children, depth)?, None)
            }
        };
        let mut needs = Column {
            min: content.min + extra,
            max: content.max + extra,
            fixed: None,
            percent: None,
        };
        if let Some(style) = style {
            let outer = |width| outer_size(&style, width, extra);
            if let Size::Px(width) = style.min_width {
                needs.min = needs.min.max(outer(width));
            }
            if let Size::Px(width) = style.max_width {
                needs.max = needs.max.min(outer(width));
            }
            needs.max = needs.max.max(needs.min);
            match style.width {
                Size::Px(width) => needs.fixed = Some(outer(width).max(needs.min)),
                Size::Percent(percent) => needs.percent = Some(percent),
                Size::Auto | Size::Calc(_) | Size::Content(_) => {}
            }
        }
        Ok(needs)
    }

    /// Content width of a table. `width` is its specified or forced width.
    pub(super) fn table_width(
        &mut self,
        table: &Table,
        style: &ComputedStyle,
        width: Option<f32>,
        available: f32,
        container_width: f32,
        depth: usize,
    ) -> Result<f32, LayoutError> {
        let content = self.table_content_widths(table, depth)?;
        let width = width.unwrap_or_else(|| content.max.min(available));
        Ok(limit_width(width, style, container_width).max(content.min))
    }

    // --------------------------------------------------------------- layout

    /// Lay out rows and cells and return the content height.
    pub(super) fn layout_table(
        &mut self,
        id: LayoutBoxId,
        table: &Table,
        style: &ComputedStyle,
        content: ContainingBlock,
        depth: usize,
    ) -> Result<f32, LayoutError> {
        for &element in &table.out_of_flow {
            self.leave_out(id, Source::Element(element), content, style, content.rect.y)?;
        }
        self.bump_inline_items(table.cells.len() + table.rows.len())?;
        if table.is_empty() {
            return Ok(content.definite_height.unwrap_or(0.0));
        }
        let columns = self.measure_columns(table, depth)?;
        let widths = distribute_width(&columns, content.rect.width - table.column_gaps());
        let spacing = table.spacing;
        let mut column_starts = Vec::with_capacity(widths.len());
        let mut x = content.rect.x + spacing.horizontal;
        for width in &widths {
            column_starts.push(x);
            x += width + spacing.horizontal;
        }

        // Lay out every cell to learn its height.
        let mut placed = Vec::with_capacity(table.cells.len());
        for cell in &table.cells {
            let width = widths[cell.column..cell.column + cell.column_span]
                .iter()
                .sum::<f32>()
                + spacing.horizontal * (cell.column_span - 1) as f32;
            placed.push(self.layout_cell(
                cell,
                style,
                column_starts[cell.column],
                width,
                content.rect.width,
                depth + 1,
            )?);
        }

        let (heights, baselines) = self.row_heights(table, &placed, content.definite_height)?;
        let mut row_starts = Vec::with_capacity(heights.len());
        let mut y = content.rect.y + spacing.vertical;
        for height in &heights {
            row_starts.push(y);
            y += height + spacing.vertical;
        }
        let bottom_of = |row: usize| row_starts[row] + heights[row];

        let row_x = content.rect.x + spacing.horizontal;
        let row_width = finite_nonneg(content.rect.width - 2.0 * spacing.horizontal);
        let mut row_boxes = Vec::with_capacity(table.rows.len());
        for group in &table.groups {
            if group.rows.is_empty() {
                continue;
            }
            let top = row_starts[group.rows.start];
            let bottom = bottom_of(group.rows.end - 1);
            let group_box = self.table_part(
                BoxKind::TableRowGroup,
                group.node,
                Rect::new(row_x, top, row_width, bottom - top),
            )?;
            self.box_mut(id)?.children.push(group_box);
            for row in group.rows.clone() {
                let rect = Rect::new(row_x, row_starts[row], row_width, heights[row]);
                let row_box = self.table_part(BoxKind::TableRow, table.rows[row].node, rect)?;
                self.box_mut(group_box)?.children.push(row_box);
                row_boxes.push(row_box);
            }
        }

        for (cell, placed) in table.cells.iter().zip(placed) {
            let top = row_starts[cell.row];
            let height = bottom_of(cell.row + cell.row_span - 1) - top;
            let free = (height - placed.height).max(0.0);
            let shift = match placed.align {
                VerticalAlign::Top => 0.0,
                VerticalAlign::Middle => free / 2.0,
                VerticalAlign::Bottom => free,
                VerticalAlign::Baseline => (baselines[cell.row] - placed.baseline).clamp(0.0, free),
            };
            for child in self.box_ref(placed.id)?.children.clone() {
                self.translate_box(child, 0.0, top + shift)?;
            }
            if shift > 0.0 {
                self.shift_static_points(placed.first_left_out, placed.id, shift);
            }
            let rect = Rect::new(column_starts[cell.column], top, placed.width, height);
            let PlacedCell { edges, .. } = placed;
            let cell_box = self.box_mut(placed.id)?;
            cell_box.rect = rect;
            cell_box.content_rect = Rect::new(
                rect.x + edges.border.left + edges.padding.left,
                rect.y + edges.border.top + edges.padding.top,
                finite_nonneg(rect.width - edges.border.horizontal() - edges.padding.horizontal()),
                finite_nonneg(rect.height - edges.border.vertical() - edges.padding.vertical()),
            );
            cell_box.border = edges.border;
            cell_box.padding = edges.padding;
            cell_box.border_sources = cell
                .borders
                .map(|borders| Box::new(borders.map(|border| border.source)));
            self.box_mut(row_boxes[cell.row])?.children.push(placed.id);
        }
        Ok(finite_nonneg(y - content.rect.y))
    }

    /// Put the captions above a table. Returns a box around both, which takes
    /// over the margins of the table.
    pub(super) fn add_captions(
        &mut self,
        table: LayoutBoxId,
        captions: &[NodeId],
        depth: usize,
    ) -> Result<LayoutBoxId, LayoutError> {
        let wrapper = self.alloc_box(BoxKind::AnonymousBlock, None)?;
        let table_box = self.box_mut(table)?;
        let margin = std::mem::take(&mut table_box.margin);
        let table_rect = table_box.rect;
        let containing =
            ContainingBlock::new(Rect::new(table_rect.x, 0.0, table_rect.width, 0.0), None);
        let mut children = Vec::with_capacity(captions.len() + 1);
        let mut y = table_rect.y;
        for &caption in captions {
            let origin = Point { x: table_rect.x, y };
            let id = self.layout_element(caption, containing, origin, None, None, depth)?;
            y += self.box_ref(id)?.outer_height();
            children.push(id);
        }
        let caption_height = y - table_rect.y;
        self.translate_box(table, 0.0, caption_height)?;
        children.push(table);
        let rect = Rect::new(
            table_rect.x,
            table_rect.y,
            table_rect.width,
            table_rect.height + caption_height,
        );
        let wrapper_box = self.box_mut(wrapper)?;
        wrapper_box.rect = rect;
        wrapper_box.content_rect = rect;
        wrapper_box.margin = margin;
        wrapper_box.children = children;
        Ok(wrapper)
    }

    fn table_part(
        &mut self,
        kind: BoxKind,
        node: Option<NodeId>,
        rect: Rect,
    ) -> Result<LayoutBoxId, LayoutError> {
        let id = self.alloc_box(kind, node)?;
        if let Some(node) = node {
            self.node_boxes.entry(node).or_insert(id);
        }
        let part = self.box_mut(id)?;
        part.rect = rect;
        part.content_rect = rect;
        Ok(id)
    }

    fn layout_cell(
        &mut self,
        cell: &Cell,
        table_style: &ComputedStyle,
        x: f32,
        width: f32,
        width_basis: f32,
        depth: usize,
    ) -> Result<PlacedCell, LayoutError> {
        let edges = self.cell_edges(cell, width_basis)?;
        let top = edges.border.top + edges.padding.top;
        let extra = edges.border.vertical() + edges.padding.vertical();
        let content = ContainingBlock::new(
            Rect::new(
                x + edges.border.left + edges.padding.left,
                top,
                finite_nonneg(width - edges.border.horizontal() - edges.padding.horizontal()),
                0.0,
            ),
            None,
        );
        let first_left_out = self.pending_out_of_flow.len();
        let (id, height, min_height, align) = match &cell.content {
            CellContent::Element(node) => {
                let style = self.element_style(*node)?;
                let id = self.alloc_box(BoxKind::TableCell, Some(*node))?;
                self.node_boxes.entry(*node).or_insert(id);
                let height = self.with_own_floats(content.rect.y, |builder| {
                    builder.layout_block_children(
                        id,
                        Source::Element(*node),
                        &style,
                        content,
                        depth + 1,
                    )
                })?;
                let smallest = [&style.height, &style.min_height]
                    .into_iter()
                    .filter_map(|size| resolve_size_height(size, None))
                    .fold(0.0, f32::max);
                let smallest = outer_size(&style, smallest, extra);
                (id, height, smallest, style.vertical_align)
            }
            CellContent::Anonymous { parent, children } => {
                let id = self.alloc_box(BoxKind::TableCell, None)?;
                let items = self.collect_flow_items_of(*parent, children, depth + 1)?;
                let height = self.with_own_floats(content.rect.y, |builder| {
                    builder.layout_flow(id, items, (false, false), table_style, content, depth + 1)
                })?;
                (id, height, extra, VerticalAlign::Baseline)
            }
        };
        let height = finite_extent(height);
        let baseline = self.first_baseline(id)?.unwrap_or(top + height);
        Ok(PlacedCell {
            id,
            edges,
            width,
            height: height + extra,
            min_height: finite_extent(min_height),
            baseline,
            align,
            first_left_out,
        })
    }

    /// The height and the baseline of every row.
    fn row_heights(
        &self,
        table: &Table,
        placed: &[PlacedCell],
        table_height: Option<f32>,
    ) -> Result<(Vec<f32>, Vec<f32>), LayoutError> {
        let mut heights = Vec::with_capacity(table.rows.len());
        for row in &table.rows {
            let specified = match row.node {
                Some(node) => resolve_size_height(&self.element_style(node)?.height, None),
                None => None,
            };
            heights.push(specified.unwrap_or(0.0));
        }
        let mut baselines = vec![0.0_f32; heights.len()];
        let cells = || table.cells.iter().zip(placed);
        for (cell, placed) in cells() {
            if placed.align == VerticalAlign::Baseline {
                baselines[cell.row] = baselines[cell.row].max(placed.baseline);
            }
        }
        let needed = |cell: &Cell, placed: &PlacedCell| {
            let shift = if placed.align == VerticalAlign::Baseline {
                baselines[cell.row] - placed.baseline
            } else {
                0.0
            };
            (placed.height + shift).max(placed.min_height)
        };
        let mut spanning = Vec::new();
        for (cell, placed) in cells() {
            let height = needed(cell, placed);
            if cell.row_span == 1 {
                heights[cell.row] = heights[cell.row].max(height);
            } else {
                spanning.push((cell, height));
            }
        }
        spanning.sort_by_key(|(cell, _)| cell.row_span);
        for (cell, height) in spanning {
            let gaps = table.spacing.vertical * (cell.row_span - 1) as f32;
            let rows = &mut heights[cell.row..cell.row + cell.row_span];
            let current: f32 = rows.iter().sum();
            stretch(rows, height - gaps - current);
        }
        if let Some(table_height) = table_height {
            let gaps = table.spacing.vertical * (heights.len() + 1) as f32;
            let current: f32 = heights.iter().sum();
            stretch(&mut heights, table_height - gaps - current);
        }
        Ok((heights, baselines))
    }
}

/// Size of a cell with its padding and border, which add up to `extra`.
fn outer_size(style: &ComputedStyle, size: f32, extra: f32) -> f32 {
    match style.box_sizing {
        BoxSizing::ContentBox => size + extra,
        BoxSizing::BorderBox => size.max(extra),
    }
}

fn max_option(a: Option<f32>, b: Option<f32>) -> Option<f32> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

/// CSS border conflict resolution: `hidden` wins, then the wider border, then
/// the more visible style. On a tie the current one stays.
fn border_beats(new: &CollapsedBorder, current: &CollapsedBorder) -> bool {
    fn rank(style: BorderStyle) -> u8 {
        match style {
            BorderStyle::None | BorderStyle::Hidden => 0,
            BorderStyle::Inset => 1,
            BorderStyle::Groove => 2,
            BorderStyle::Outset => 3,
            BorderStyle::Ridge => 4,
            BorderStyle::Dotted => 5,
            BorderStyle::Dashed => 6,
            BorderStyle::Solid => 7,
            BorderStyle::Double => 8,
        }
    }
    if current.style == BorderStyle::Hidden {
        return false;
    }
    new.style == BorderStyle::Hidden
        || new.width > current.width
        || (new.width == current.width && rank(new.style) > rank(current.style))
}

/// Give `extra` to columns, preferring those without a specified width, in
/// proportion to their preferred widths.
fn widen(columns: &mut [Column], extra: f32, field: impl Fn(&mut Column) -> &mut f32) {
    if extra <= 0.0 {
        return;
    }
    let is_auto = |column: &Column| column.percent.is_none() && column.fixed.is_none();
    let is_not_percent = |column: &Column| column.percent.is_none();
    let eligible: Vec<usize> = [
        &is_auto as &dyn Fn(&Column) -> bool,
        &is_not_percent,
        &|_| true,
    ]
    .into_iter()
    .map(|test| (0..columns.len()).filter(|&i| test(&columns[i])).collect())
    .find(|indices: &Vec<usize>| !indices.is_empty())
    .unwrap_or_default();
    let weights: Vec<f32> = eligible.iter().map(|&index| columns[index].max).collect();
    for (&index, share) in eligible.iter().zip(shares(&weights, extra)) {
        *field(&mut columns[index]) += share;
    }
}

/// Make rows taller by `extra` in total, in proportion to their heights.
fn stretch(rows: &mut [f32], extra: f32) {
    if extra > 0.0 {
        let extras = shares(rows, extra);
        for (row, extra) in rows.iter_mut().zip(extras) {
            *row += extra;
        }
    }
}

/// Split `total` in proportion to `weights`, or evenly if they are all zero.
fn shares(weights: &[f32], total: f32) -> Vec<f32> {
    let sum: f32 = weights.iter().sum();
    weights
        .iter()
        .map(|weight| {
            if sum > 0.0 {
                total * weight / sum
            } else {
                total / weights.len() as f32
            }
        })
        .collect()
}

/// Final column widths for a table whose columns share `available`.
///
/// Following CSS Tables, widths lie between two of these increasingly generous
/// guesses: everything at its minimum, then percentage columns, then fixed ones,
/// then all others at their preferred width. Any space beyond that goes to the
/// columns without a specified width.
fn distribute_width(columns: &[Column], available: f32) -> Vec<f32> {
    let available = finite_nonneg(available);
    let percent = |column: &Column| {
        column
            .percent
            .map(|percent| (available * percent / 100.0).max(column.min))
    };
    let guesses: [Vec<f32>; 4] = [
        columns.iter().map(|column| column.min).collect(),
        columns
            .iter()
            .map(|column| percent(column).unwrap_or(column.min))
            .collect(),
        columns
            .iter()
            .map(|column| {
                percent(column).unwrap_or(if column.fixed.is_some() {
                    column.max
                } else {
                    column.min
                })
            })
            .collect(),
        columns
            .iter()
            .map(|column| percent(column).unwrap_or(column.max))
            .collect(),
    ];
    let sums: Vec<f32> = guesses.iter().map(|guess| guess.iter().sum()).collect();
    if available <= sums[0] {
        return guesses[0].clone();
    }
    for index in 1..guesses.len() {
        if available <= sums[index] {
            let (from, to) = (&guesses[index - 1], &guesses[index]);
            let progress = (available - sums[index - 1]) / (sums[index] - sums[index - 1]);
            return from
                .iter()
                .zip(to)
                .map(|(from, to)| from + (to - from) * progress)
                .collect();
        }
    }
    let mut result: Vec<Column> = columns
        .iter()
        .zip(&guesses[3])
        .map(|(column, &width)| Column {
            max: width,
            ..*column
        })
        .collect();
    let extra = available - sums[3];
    // Columns that are entirely empty stay so if others can take the space.
    widen(&mut result, extra, |column| &mut column.max);
    result.into_iter().map(|column| column.max).collect()
}
