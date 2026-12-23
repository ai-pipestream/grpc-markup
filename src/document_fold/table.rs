// SPDX-License-Identifier: Apache-2.0

//! The tables of the Document fold: rows as the wire sends them, the cells
//! that hold structure of their own, and the dense grid over both.

use std::ops::Range;

use prost::Message;

use super::{
    Adjacent, BODY_REF, DocumentFold, RICH_CELL_GROUP, Site, doc_label, doc_spans, horizontal, int,
    int_from_usize, line_prov, reference, vertical,
};
use crate::document::v1 as doc;
use crate::proto::v1 as pb;

/// A table being assembled from `table_start` / `table_row` / `table_end`.
pub(super) struct PendingTable {
    /// The wire identifier rows and the end event carry.
    reference: String,
    /// Everything about the item except its arena position, which is only
    /// known when it is appended at `table_end`.
    item: doc::TableItem,
    /// The rows as the source wrote them: one entry per cell the row
    /// declares, with the column the wire placed it at. Short rows, spans
    /// and overlaps are settled by [`dense_table_data`] once the table's
    /// whole shape is known.
    rows: Vec<Vec<doc::TableCell>>,
    /// The column geometry the source declared, empty when it declared
    /// none.
    columns: Vec<doc::TableColumnSchema>,
    /// Cross references the cells' runs carry, positioned inside this table
    /// and waiting for the table's own arena index: (index in the flat cell
    /// list, span, the key it points at).
    cell_refs: Vec<(usize, usize, String)>,
    /// Anchors the cells' runs declare, in first-declaration order.
    cell_anchors: Vec<String>,
    /// Arena indexes of the rich-cell groups the rows created, waiting for
    /// the table's own arena index to become their parent, the way the
    /// cells' references wait for it.
    cell_groups: Vec<usize>,
    /// How many cells the rows so far hold: the flat index of the next
    /// row's first cell.
    cell_count: usize,
}

impl DocumentFold {
    pub(super) fn on_table_start(&mut self, start: &pb::TableStart) {
        self.lists.clear();
        self.adjacent = Adjacent::Nothing;
        // An unclosed predecessor cannot happen on a conformant stream, but
        // dropping its rows silently if it did would be worse than keeping
        // them.
        if let Some(previous) = self.table.take() {
            self.append_table(previous);
        }
        let mut captions = Vec::new();
        if let Some(caption) = start.caption.as_ref().filter(|c| !c.is_empty()) {
            // The caption is an item in its own right — the Document plane
            // references captions, it does not inline them — so it is
            // created first and the table points at it.
            let parent = self.current_parent();
            let caption_ref = format!("#/texts/{}", self.document.texts.len());
            let base = self.text_base(
                &caption_ref,
                &parent,
                &pb::TextBlock {
                    text: caption.clone(),
                    source_line: start.source_line,
                    ..pb::TextBlock::default()
                },
                doc::DocItemLabel::Caption,
            );
            self.document.texts.push(doc::BaseTextItem {
                item: Some(doc::base_text_item::Item::Text(doc::TextItem {
                    base: Some(base),
                })),
            });
            self.link_child(&parent, &caption_ref);
            captions.push(reference(&caption_ref));
        }
        // The parent is the ladder as it stood when the table opened, not
        // as it stands when the last row lands.
        let parent = self.current_parent();
        self.table = Some(PendingTable {
            reference: start.table_ref.clone(),
            item: doc::TableItem {
                parent: Some(reference(&parent)),
                content_layer: doc::ContentLayer::Body as i32,
                label: doc::DocItemLabel::Table as i32,
                prov: line_prov(start.source_line),
                captions,
                source: vec![self.collector_source()],
                ..doc::TableItem::default()
            },
            rows: Vec::new(),
            columns: start.columns.iter().map(column_schema).collect(),
            cell_refs: Vec::new(),
            cell_anchors: start
                .anchor_id
                .iter()
                .filter(|id| !id.is_empty())
                .cloned()
                .collect(),
            cell_groups: Vec::new(),
            cell_count: 0,
        });
    }

    /// Keep one wire row as the source wrote it. The wire's `column_index`
    /// already accounts for the spans before each cell, so it is the
    /// column the cell asks for; [`dense_table_data`] settles the asks
    /// against each other once the whole table is known.
    pub(super) fn on_table_row(&mut self, row: &pb::TableRow) {
        if self
            .table
            .as_ref()
            .is_none_or(|table| table.reference != row.table_ref)
        {
            return;
        }
        // A rich cell's blocks become their group first: the group arena
        // is independent of the pending table, and the group names the
        // cell's `ref` before the cell exists.
        let rich: Vec<Option<usize>> = row
            .cells
            .iter()
            .map(|cell| (!cell.blocks.is_empty()).then(|| self.rich_cell_group(&cell.blocks)))
            .collect();
        let Some(table) = self.table.as_mut() else {
            return;
        };
        // The row's position among the rows kept, which is the row offset
        // the dense grid gives its cells; and where its cells land in the
        // flat list, which densification keeps in source order, so a cell
        // run can name its own position before the table has an arena
        // index.
        let row_index = open_row(&mut table.rows, row.row_index);
        let header_row = heads_columns(row);
        let flat_base = table.cell_count;
        let mut cells = Vec::with_capacity(row.cells.len());
        for (position, cell) in row.cells.iter().enumerate() {
            for (span, run) in cell.spans.iter().enumerate() {
                if let Some(anchor) = run.anchor_id.as_ref().filter(|id| !id.is_empty()) {
                    table.cell_anchors.push(anchor.clone());
                }
                if let Some(key) = run.reference.as_ref().filter(|key| !key.is_empty()) {
                    table
                        .cell_refs
                        .push((flat_base + position, span, key.clone()));
                }
            }
            let mut doc_cell = source_cell(cell, row_index, header_row);
            if let Some(group) = rich[position] {
                table.cell_groups.push(group);
                doc_cell.r#ref = Some(reference(&format!("#/groups/{group}")));
            }
            cells.push(doc_cell);
        }
        table.cell_count += cells.len();
        table.rows.push(cells);
    }

    pub(super) fn on_table_end(&mut self, end: &pb::TableEnd) {
        let Some(table) = self.table.as_ref() else {
            return;
        };
        if table.reference != end.table_ref {
            return;
        }
        let pending = self.table.take().expect("checked just above");
        self.append_table(pending);
    }

    /// Add the rows without cells that end a table. No later `row_index`
    /// can skip them, so the spans that reach them say they are there,
    /// where the format's fold never lets a span leave the table.
    fn close_rows(&self, rows: &mut Vec<Vec<doc::TableCell>>) {
        if !self.spans_stay_in_table {
            return;
        }
        let end = rows.iter().flatten().map(|cell| cell_footprint(cell).0.end);
        let end = end.max().unwrap_or(0).max(rows.len());
        rows.resize_with(end, Vec::new);
    }

    /// Give the finished table its arena slot and link it in.
    pub(super) fn append_table(&mut self, pending: PendingTable) {
        let mut item = pending.item;
        let index = self.document.tables.len();
        item.self_ref = format!("#/tables/{index}");
        // The table's position is only knowable here, which is why its
        // cells' runs waited for it. An anchor a cell declares points at
        // the table and states no range: the plane addresses items, and a
        // range into "the table's text" would name nothing.
        for anchor in pending.cell_anchors {
            self.anchors.entry(anchor).or_insert(doc::FineRef {
                r#ref: item.self_ref.clone(),
                range: None,
            });
        }
        for (flat, span, key) in pending.cell_refs {
            self.pending_refs.push((
                Site::Cell {
                    table: index,
                    flat,
                    span,
                },
                key,
            ));
        }
        let mut rows = pending.rows;
        self.close_rows(&mut rows);
        let mut data = dense_table_data(rows);
        data.columns = pending.columns;
        item.data = Some(data);
        let self_ref = item.self_ref.clone();
        // The rich-cell groups were minted while the table streamed; now
        // that the table has its arena slot, both halves of the link land:
        // the group names the table as its parent and the table lists it.
        for group in pending.cell_groups {
            let group_ref = format!("#/groups/{group}");
            if let Some(item_group) = self.document.groups.get_mut(group) {
                item_group.parent = Some(reference(&self_ref));
            }
            item.children.push(reference(&group_ref));
        }
        let parent = item
            .parent
            .as_ref()
            .map_or_else(|| BODY_REF.to_owned(), |parent| parent.r#ref.clone());
        self.document.tables.push(item);
        self.link_child(&parent, &self_ref);
    }

    /// A rich cell's blocks as the group the cell's `ref` points at:
    /// the shape of a rich table cell, where the flat cell text stays the
    /// display text and the structure survives as real items.
    ///
    /// Returns the group's arena index. The group's parent is the owning
    /// table, whose arena position only [`append_table`](Self::append_table)
    /// knows — it patches both halves of the link, the way it resolves the
    /// cells' waiting references. A table nested inside a cell knows its
    /// own position immediately and patches its own groups on the spot.
    fn rich_cell_group(&mut self, blocks: &[pb::CellBlock]) -> usize {
        let index = self.document.groups.len();
        let self_ref = format!("#/groups/{index}");
        self.document.groups.push(doc::GroupItem {
            self_ref: self_ref.clone(),
            parent: None,
            children: Vec::new(),
            content_layer: doc::ContentLayer::Body as i32,
            source: vec![self.collector_source()],
            name: Some(RICH_CELL_GROUP.to_owned()),
            label: doc::GroupLabel::Unspecified as i32,
            label_raw: Some(RICH_CELL_GROUP.to_owned()),
            ..doc::GroupItem::default()
        });
        let mut picture = None;
        for block in blocks {
            // Each child links itself into the group, in block order.
            let item_ref = self.cell_block(block, &self_ref);
            let is_caption = matches!(
                block.kind.as_ref(),
                Some(pb::cell_block::Kind::Text(text))
                    if text.label == pb::BlockLabel::Caption as i32 && text.role.is_empty()
            );
            // A caption belongs to the picture right before it.
            if is_caption
                && let Some(picture) = picture.take().and_then(|at: String| self.picture_at(&at))
            {
                picture.captions.extend(item_ref.as_deref().map(reference));
            }
            picture = item_ref.filter(|at| at.starts_with("#/pictures/"));
        }
        index
    }

    /// One cell block as a real item under the cell's group, returning the
    /// ref of the text or picture it became.
    fn cell_block(&mut self, block: &pb::CellBlock, parent: &str) -> Option<String> {
        match block.kind.as_ref()? {
            pb::cell_block::Kind::Text(text) => Some(self.cell_text(text, parent)),
            pb::cell_block::Kind::Image(image) => {
                Some(self.append_picture(image, parent, Vec::new()))
            }
            pb::cell_block::Kind::Table(table) => {
                self.cell_table(table, parent);
                None
            }
        }
    }

    /// A text block of a rich cell: the same fold as a streamed block,
    /// minus the document-level state (heading ladder, list stack, caption
    /// adjacency) a cell never joins.
    fn cell_text(&mut self, block: &pb::TextBlock, parent: &str) -> String {
        let label = pb::BlockLabel::try_from(block.label).unwrap_or_default();
        let self_ref = format!("#/texts/{}", self.document.texts.len());
        let base = self.text_base(&self_ref, parent, block, doc_label(label));
        let variant = self.text_variant(label, block, base);
        let index = self.document.texts.len();
        self.document.texts.push(doc::BaseTextItem {
            item: Some(variant),
        });
        self.register_refs(index, &self_ref, block);
        self.link_child(parent, &self_ref);
        self_ref
    }

    /// A table nested in a rich cell, folded as a real table item child of
    /// the cell's group. Unlike the streamed table it knows its arena slot
    /// up front, so its own rich cells link without waiting.
    ///
    /// The slot is claimed before the rows fold: a rich cell can hold a
    /// table of its own, which folds first and would otherwise take this
    /// table's index.
    fn cell_table(&mut self, table: &pb::CellTable, parent: &str) {
        let index = self.document.tables.len();
        self.document.tables.push(doc::TableItem::default());
        let self_ref = format!("#/tables/{index}");
        let mut item = doc::TableItem {
            self_ref: self_ref.clone(),
            parent: Some(reference(parent)),
            content_layer: doc::ContentLayer::Body as i32,
            label: doc::DocItemLabel::Table as i32,
            source: vec![self.collector_source()],
            ..doc::TableItem::default()
        };
        if let Some(caption) = table.caption.as_ref().filter(|c| !c.is_empty()) {
            // The streamed table's rule: the caption is its own item and
            // the table points at it. It parents to the table itself: the
            // cell's group holds the table, not the table's caption.
            let caption_ref = format!("#/texts/{}", self.document.texts.len());
            let base = self.text_base(
                &caption_ref,
                &self_ref,
                &pb::TextBlock {
                    text: caption.clone(),
                    ..pb::TextBlock::default()
                },
                doc::DocItemLabel::Caption,
            );
            self.document.texts.push(doc::BaseTextItem {
                item: Some(doc::base_text_item::Item::Text(doc::TextItem {
                    base: Some(base),
                })),
            });
            item.children.push(reference(&caption_ref));
            item.captions.push(reference(&caption_ref));
        }
        let mut rows: Vec<Vec<doc::TableCell>> = Vec::with_capacity(table.rows.len());
        let mut flat_base = 0usize;
        for row in &table.rows {
            // The same positions the streamed table hands its cells: the
            // row's place among the rows kept, and the cell's place in the
            // flat list, which densification keeps in source order.
            let row_index = open_row(&mut rows, row.row_index);
            let header_row = heads_columns(row);
            let mut row_cells = Vec::with_capacity(row.cells.len());
            for (position, cell) in row.cells.iter().enumerate() {
                // The same run bookkeeping the streamed table does, except
                // the arena index is known, so the sites are immediate.
                for (span, run) in cell.spans.iter().enumerate() {
                    if let Some(anchor) = run.anchor_id.as_ref().filter(|id| !id.is_empty()) {
                        self.anchors.entry(anchor.clone()).or_insert(doc::FineRef {
                            r#ref: self_ref.clone(),
                            range: None,
                        });
                    }
                    if let Some(key) = run.reference.as_ref().filter(|key| !key.is_empty()) {
                        self.pending_refs.push((
                            Site::Cell {
                                table: index,
                                flat: flat_base + position,
                                span,
                            },
                            key.clone(),
                        ));
                    }
                }
                let mut doc_cell = source_cell(cell, row_index, header_row);
                if !cell.blocks.is_empty() {
                    let group = self.rich_cell_group(&cell.blocks);
                    let group_ref = format!("#/groups/{group}");
                    self.document.groups[group].parent = Some(reference(&self_ref));
                    item.children.push(reference(&group_ref));
                    doc_cell.r#ref = Some(reference(&group_ref));
                }
                row_cells.push(doc_cell);
            }
            flat_base += row_cells.len();
            rows.push(row_cells);
        }
        self.close_rows(&mut rows);
        item.data = Some(dense_table_data(rows));
        self.document.tables[index] = item;
        self.link_child(parent, &self_ref);
    }
}

/// True for a row flagged as a header, and for one that holds nothing but
/// header cells, which not every format flags.
fn heads_columns(row: &pb::TableRow) -> bool {
    row.is_header || row.cells.iter().all(|cell| cell.is_header)
}

/// Whether the reader of a format ends every span inside its table, so that a
/// span past the last row sent stands for rows without cells.
pub(super) fn ends_spans_in_table(format: pb::MarkupFormat) -> bool {
    matches!(format, pb::MarkupFormat::Html | pb::MarkupFormat::Latex)
}

/// A wire cell as the Document cell the source asked for: its row is the
/// row's place among the rows kept, its column the one the wire placed it
/// at, its spans as declared. [`dense_table_data`] settles the ask against
/// the other cells once the table's shape is known.
fn source_cell(cell: &pb::TableCell, row: usize, header_row: bool) -> doc::TableCell {
    let row_span = int(cell.row_span.max(1));
    let col_span = int(cell.column_span.max(1));
    let start_row = int_from_usize(row);
    let start_col = int(cell.column_index);
    doc::TableCell {
        row_span,
        col_span,
        start_row_offset_idx: start_row,
        end_row_offset_idx: start_row.saturating_add(row_span),
        start_col_offset_idx: start_col,
        end_col_offset_idx: start_col.saturating_add(col_span),
        text: cell.text.clone(),
        // A header cell among data cells heads its row, any other its column.
        column_header: header_row,
        row_header: cell.is_header && !header_row,
        spans: doc_spans(&cell.spans),
        align: horizontal(cell.align).map(|align| align as i32),
        valign: vertical(cell.valign).map(|valign| valign as i32),
        ..doc::TableCell::default()
    }
}

/// The offset the row the wire calls `row_index` has among `rows`, after
/// adding the rows the index skips: rows that hold no cells of their own.
fn open_row(rows: &mut Vec<Vec<doc::TableCell>>, row_index: u32) -> usize {
    let at = usize::try_from(row_index).unwrap_or(usize::MAX);
    if at > rows.len() {
        rows.resize_with(at, Vec::new);
    }
    rows.len()
}

/// The rows and the columns a cell's offsets cover, as half-open ranges.
pub(super) fn cell_footprint(cell: &doc::TableCell) -> (Range<usize>, Range<usize>) {
    let at = |offset: i32| usize::try_from(offset).unwrap_or(0);
    (
        at(cell.start_row_offset_idx)..at(cell.end_row_offset_idx),
        at(cell.start_col_offset_idx)..at(cell.end_col_offset_idx),
    )
}

/// The grid is materialised while it holds at most this many positions
/// per real cell, so a table of a few cells with enormous spans does not
/// expand into millions of copies of them. `table_cells` is complete
/// either way; a consumer that needs the grid of such a table derives it
/// from the offsets, which is what the grid states.
const GRID_POSITIONS_PER_CELL: usize = 8;

/// Below this many positions the grid is always materialised: the ratio
/// only matters once a table is large enough for the copies to cost.
const MIN_GRID_POSITIONS: usize = 65_536;

/// The grid is also materialised only while its encoded size stays within
/// this many times the encoded size of the real cells. Positions alone do
/// not bound it: one cell of a few megabytes spanning a thousand columns
/// and sixty rows is well under the position floor and would be copied
/// sixty thousand times.
const GRID_BYTES_PER_CELL_BYTE: usize = 4;

/// Below this many encoded bytes the grid is always materialised, so a
/// small table with one wide header is not denied its grid by the ratio.
const GRID_BYTES_FLOOR: usize = 1 << 20;

/// Above this many encoded bytes the grid is never materialised, whatever
/// the ratio says: the document cap is 256 MiB and the grid of a table
/// that large is a second copy of it nobody can afford.
const GRID_BYTES_CEILING: usize = 64 << 20;

/// One placed cell as the rows under its own see it: the columns it holds,
/// the first row it no longer covers, and its index in `table_cells`.
#[derive(Debug, Clone, Copy)]
struct Lane {
    start: usize,
    end: usize,
    until: usize,
    flat: usize,
}

/// Both shapes of a table's cells from the rows as the source wrote them.
///
/// `table_cells` is every source cell once, in source order, placed so
/// that no two overlap: a cell lands at the first free column at or after
/// the one it asked for, its column span is cut where the next cell on
/// that row begins and its row span where the table ends. The earlier
/// cell wins every contest, which is the HTML table model's own rule and
/// what the per-format folds already apply to their own spans; this is
/// the backstop for a source that states overlapping offsets outright, so
/// that the two shapes agree with each other and with the offsets.
///
/// `grid` is the dense reading of those cells: `num_rows` rows of
/// `num_cols` entries, each the cell whose span covers that position (the
/// same cell repeated across every position it spans, rows included), or
/// an empty single-position cell where no span reaches. A renderer walks
/// it without knowing about spans; an analyzer reads `table_cells` and
/// sees each cell once.
///
/// `num_rows` is the number of source rows and `num_cols` the furthest
/// column any cell reaches, so a row span that ran past the last row is
/// clamped rather than inventing rows the source never wrote.
fn dense_table_data(rows: Vec<Vec<doc::TableCell>>) -> doc::TableData {
    let num_rows = rows.len();
    let mut cells: Vec<doc::TableCell> = Vec::with_capacity(rows.iter().map(Vec::len).sum());
    // The cells still covering the row being placed, sorted by column and
    // pairwise disjoint: every cell placed so far whose span reaches this
    // far down, from this row or the ones above.
    let mut open: Vec<Lane> = Vec::new();
    for (row, source) in rows.into_iter().enumerate() {
        open.retain(|lane| lane.until > row);
        for mut cell in source {
            let (asked_rows, asked_cols) = cell_footprint(&cell);
            let height = asked_rows.len().clamp(1, num_rows - row);
            let mut start = asked_cols.start;
            let mut width = asked_cols.len().max(1);
            // Slide right past every lane holding the asked column, then
            // cut the width where the next lane begins.
            let mut at = open.partition_point(|lane| lane.start <= start);
            while at > 0 && open[at - 1].end > start {
                start = open[at - 1].end;
                at = open.partition_point(|lane| lane.start <= start);
            }
            if let Some(next) = open.get(at) {
                width = width.min(next.start - start);
            }
            let end = start.saturating_add(width);
            open.insert(
                at,
                Lane {
                    start,
                    end,
                    until: row + height,
                    flat: cells.len(),
                },
            );
            cell.start_row_offset_idx = int_from_usize(row);
            cell.end_row_offset_idx = int_from_usize(row + height);
            cell.row_span = int_from_usize(height);
            cell.start_col_offset_idx = int_from_usize(start);
            cell.end_col_offset_idx = int_from_usize(end);
            cell.col_span = int_from_usize(width);
            cells.push(cell);
        }
    }
    let num_cols = cells
        .iter()
        .map(|cell| cell_footprint(cell).1.end)
        .max()
        .unwrap_or(0);
    let grid = if grid_affordable(&cells, num_rows, num_cols) {
        dense_grid(&cells, num_rows, num_cols)
    } else {
        Vec::new()
    };
    doc::TableData {
        num_rows: int_from_usize(num_rows),
        num_cols: int_from_usize(num_cols),
        table_cells: cells,
        grid,
        ..doc::TableData::default()
    }
}

/// Whether the dense grid of these placed cells is worth sending: within
/// the position budget and within the byte budget, both stated against
/// the real cells so that a table costs at most a small multiple of
/// itself, never a multiple of what its spans claim.
fn grid_affordable(cells: &[doc::TableCell], num_rows: usize, num_cols: usize) -> bool {
    let positions = num_rows.saturating_mul(num_cols);
    if positions > MIN_GRID_POSITIONS.max(cells.len().saturating_mul(GRID_POSITIONS_PER_CELL)) {
        return false;
    }
    let mut real_bytes = 0usize;
    let mut covered = 0usize;
    let mut grid_bytes = 0usize;
    for cell in cells {
        let (rows, cols) = cell_footprint(cell);
        let area = rows.len().saturating_mul(cols.len());
        let bytes = cell.encoded_len();
        real_bytes = real_bytes.saturating_add(bytes);
        covered = covered.saturating_add(area);
        grid_bytes = grid_bytes.saturating_add(bytes.saturating_mul(area));
    }
    let fillers = positions.saturating_sub(covered);
    grid_bytes = grid_bytes.saturating_add(fillers.saturating_mul(filler_cell(0, 0).encoded_len()));
    grid_bytes <= GRID_BYTES_CEILING
        && grid_bytes <= GRID_BYTES_FLOOR.max(real_bytes.saturating_mul(GRID_BYTES_PER_CELL_BYTE))
}

/// The dense grid over cells already placed without overlap, in row-major
/// order: each cell at every position its footprint covers, fillers
/// everywhere else.
fn dense_grid(cells: &[doc::TableCell], num_rows: usize, num_cols: usize) -> Vec<doc::TableRow> {
    let mut grid = Vec::with_capacity(num_rows);
    let mut open: Vec<Lane> = Vec::new();
    let mut next = 0;
    for row in 0..num_rows {
        open.retain(|lane| lane.until > row);
        // The cells are in row-major order, so the ones starting on this
        // row are the next run of them.
        while let Some(cell) = cells.get(next) {
            let (rows, cols) = cell_footprint(cell);
            if rows.start != row {
                break;
            }
            let lane = Lane {
                start: cols.start,
                end: cols.end,
                until: rows.end,
                flat: next,
            };
            let at = open.partition_point(|open| open.start < lane.start);
            open.insert(at, lane);
            next += 1;
        }
        let mut entries = Vec::with_capacity(num_cols);
        for lane in &open {
            while entries.len() < lane.start {
                entries.push(filler_cell(row, entries.len()));
            }
            for _ in lane.start..lane.end {
                entries.push(cells[lane.flat].clone());
            }
        }
        while entries.len() < num_cols {
            entries.push(filler_cell(row, entries.len()));
        }
        grid.push(doc::TableRow { cells: entries });
    }
    grid
}

/// The empty cell a dense grid shows at a position no span reaches:
/// one row by one column, with nothing in it.
fn filler_cell(row: usize, col: usize) -> doc::TableCell {
    let (row, col) = (int_from_usize(row), int_from_usize(col));
    doc::TableCell {
        row_span: 1,
        col_span: 1,
        start_row_offset_idx: row,
        end_row_offset_idx: row.saturating_add(1),
        start_col_offset_idx: col,
        end_col_offset_idx: col.saturating_add(1),
        ..doc::TableCell::default()
    }
}

/// One declared column as the Document plane's own column schema.
///
/// A markup table declares geometry, not a schema: there is no column name
/// to state, and `name` is presence-tracked precisely so a geometry-only
/// column says nothing rather than saying "".
fn column_schema(column: &pb::ColumnSpec) -> doc::TableColumnSchema {
    // A bare number is a page-unit width; `20%` and `5cm` are spellings
    // the schema keeps verbatim rather than mangling into one.
    let declared = column
        .width
        .as_deref()
        .map(str::trim)
        .filter(|width| !width.is_empty());
    let width = declared.and_then(|width| width.parse::<f64>().ok());
    doc::TableColumnSchema {
        name: None,
        width,
        width_raw: declared.filter(|_| width.is_none()).map(str::to_owned),
        align: horizontal(column.align).map(|align| align as i32),
        valign: vertical(column.valign).map(|valign| valign as i32),
        ..doc::TableColumnSchema::default()
    }
}
