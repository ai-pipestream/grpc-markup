// SPDX-License-Identifier: Apache-2.0

//! Tables of the HTML fold: the grid, the column geometry and the cells.

use scraper::ElementRef;

use super::cell::{cell_blocks, cell_inline, is_rich_cell};
use super::{child_element, collapse, text_of};
use crate::proto::v1 as pb;
use crate::table_spans::{Asked, Placed, SpanTracker};

/// The most column specs one table's `<col>` declarations may produce.
const MAX_COLUMN_SPECS: usize = 16_384;

/// The column geometry a table's `<colgroup>` and `<col>` elements
/// declare, expanded so index N of the result is column N.
pub(super) fn column_specs(table: &ElementRef<'_>) -> Vec<pb::ColumnSpec> {
    let mut specs = Vec::new();
    let columns = table
        .child_elements()
        .flat_map(|child| match child.value().name() {
            "colgroup" => child.child_elements().collect::<Vec<_>>(),
            "col" => vec![child],
            _ => Vec::new(),
        })
        .filter(|column| column.value().name() == "col");
    for column in columns {
        let spec = pb::ColumnSpec {
            align: attr_alignment(&column, "align") as i32,
            valign: attr_alignment(&column, "valign") as i32,
            width: column
                .attr("width")
                .map(str::trim)
                .filter(|width| !width.is_empty())
                .map(str::to_owned),
        };
        // `span` repeats one declaration across that many columns.
        let repeat = column
            .attr("span")
            .and_then(|span| span.trim().parse::<usize>().ok())
            .unwrap_or(1)
            .clamp(1, 1024);
        let repeat = repeat.min(MAX_COLUMN_SPECS - specs.len());
        specs.extend(std::iter::repeat_n(spec, repeat));
        if specs.len() == MAX_COLUMN_SPECS {
            break;
        }
    }
    specs
}

/// One alignment attribute as the wire's own vocabulary.
fn attr_alignment(element: &ElementRef<'_>, name: &str) -> pb::Alignment {
    match element
        .attr(name)
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("left") => pb::Alignment::Left,
        Some("center" | "centre") => pb::Alignment::Center,
        Some("right") => pb::Alignment::Right,
        Some("justify") => pb::Alignment::Justify,
        Some("top") => pb::Alignment::Top,
        Some("middle") => pb::Alignment::Middle,
        Some("bottom") => pb::Alignment::Bottom,
        _ => pb::Alignment::Unspecified,
    }
}

/// The rows of one `<table>`: `thead`, `tbody` and `tfoot` unwrapped in
/// the order they render, header cells and rows flagged, and `rowspan` /
/// `colspan` applied through an occupancy grid. A `rowspan` ends with its
/// row group.
///
/// Two kinds of `<tr>` have no row of their own in the result:
///
/// - One without cells. Where a rowspan covers it, it still counts as a
///   row, which `row_index` says by skipping it, or the rowspan by reaching
///   past the last row; elsewhere it is nothing.
/// - One of only `th` cells that all span down: row headers written ahead
///   of the rows they head. A browser gives it no height, so its cells
///   start in the next row instead (see [`joins_next_row`]).
///
/// `table_ref` stays empty on the result: the emitter stamps the identity
/// of a streamed table, and a table nested in a cell has no stream
/// identity of its own.
pub(super) fn table_rows(
    element: &ElementRef<'_>,
    source: &pb::CollectorSource,
) -> Vec<pb::TableRow> {
    let mut out = Vec::new();
    let mut first_row = 0;
    for group in row_groups(element) {
        first_row += group_rows(&group, first_row, source, &mut out);
    }
    out
}

/// The `<tr>`s of each row group of a table, in the order they render: the
/// first `thead` comes first and the first `tfoot` last wherever they are
/// written, and any other is a group like a `tbody`.
fn row_groups<'d>(table: &ElementRef<'d>) -> Vec<Vec<ElementRef<'d>>> {
    let mut groups: Vec<Vec<ElementRef<'d>>> = Vec::new();
    let mut head = None;
    let mut foot = None;
    // Rows outside every group follow each other as one.
    let mut loose = false;
    for child in table.child_elements() {
        let name = child.value().name();
        let is_row = |row: &ElementRef<'d>| row.value().name() == "tr";
        match name {
            "tr" if loose => groups.last_mut().expect("a loose group").push(child),
            "tr" => groups.push(vec![child]),
            "thead" if head.is_none() => {
                head = Some(child.child_elements().filter(is_row).collect());
            }
            "tfoot" if foot.is_none() => {
                foot = Some(child.child_elements().filter(is_row).collect());
            }
            "thead" | "tbody" | "tfoot" => {
                groups.push(child.child_elements().filter(is_row).collect());
            }
            _ => continue,
        }
        loose = name == "tr";
    }
    head.into_iter().chain(groups).chain(foot).collect()
}

/// One cell where the source's own rows put it.
struct SourceCell<'d> {
    element: ElementRef<'d>,
    placed: Placed,
}

/// Append the rows of one row group, the first of them at `first_row` of
/// the table, and return how many rows the group has.
fn group_rows(
    group: &[ElementRef<'_>],
    first_row: u32,
    source: &pb::CollectorSource,
    out: &mut Vec<pb::TableRow>,
) -> u32 {
    // The spans are placed as lanes, so the cost is proportional to the
    // cells and never to the area a hostile `rowspan` times `colspan`
    // claims; the table model's own limits are applied there too.
    let mut tracker = SpanTracker::new(group.len());
    let mut rows: Vec<Vec<SourceCell<'_>>> = Vec::with_capacity(group.len());
    // Per row: whether a cell above reaches it, and whether one ends in it.
    let mut covered = vec![false; group.len()];
    let mut ends_here = vec![false; group.len()];
    let mut covered_until = 0;
    for (index, row) in group.iter().enumerate() {
        covered[index] = covered_until > index;
        tracker.begin_row(u32::try_from(index).unwrap_or(u32::MAX));
        let cells: Vec<_> = row
            .child_elements()
            .filter(|cell| matches!(cell.value().name(), "td" | "th"))
            .map(|element| SourceCell {
                placed: tracker.place(Asked {
                    column_span: span_attr(&element, "colspan").unwrap_or(1),
                    // Zero asks for the rest of the row group.
                    row_span: match span_attr(&element, "rowspan") {
                        Some(0) => u32::MAX,
                        asked => asked.unwrap_or(1),
                    },
                }),
                element,
            })
            .collect();
        tracker.end_row();
        for cell in &cells {
            let end = index + cell.placed.row_span as usize;
            covered_until = covered_until.max(end);
            ends_here[end - 1] = true;
        }
        rows.push(cells);
    }

    let kept: Vec<bool> = (0..rows.len())
        .map(|index| {
            if rows[index].is_empty() {
                covered[index]
            } else {
                !joins_next_row(&rows, &ends_here, index)
            }
        })
        .collect();
    // `position[n]` is how many rows are kept above source row `n`, so a
    // joined row has the position of the row after it.
    let mut position = Vec::with_capacity(kept.len() + 1);
    position.push(0u32);
    for keep in &kept {
        position.push(position[position.len() - 1] + u32::from(*keep));
    }

    let mut joined: Vec<pb::TableCell> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let in_head = group[index]
            .parent()
            .and_then(ElementRef::wrap)
            .is_some_and(|parent| parent.value().name() == "thead");
        let mut cells = std::mem::take(&mut joined);
        for cell in row {
            let mut placed = cell.placed;
            placed.row_span = position[index + placed.row_span as usize] - position[index];
            cells.push(table_cell(&cell.element, placed, in_head, source));
        }
        if !kept[index] {
            joined = cells;
            continue;
        }
        if cells.is_empty() {
            continue;
        }
        cells.sort_by_key(|cell| cell.column_index);
        out.push(pb::TableRow {
            table_ref: String::new(),
            row_index: first_row + position[index],
            is_header: cells.iter().all(|cell| cell.is_header),
            cells,
        });
    }
    position[position.len() - 1]
}

/// Whether the cells of row `index` start in the next row instead: they are
/// row headers that all span down, and no cell from above ends in this row,
/// which would move the cells of the next one. Of several such rows in a
/// row, only the last joins.
fn joins_next_row(rows: &[Vec<SourceCell<'_>>], ends_here: &[bool], index: usize) -> bool {
    let only_row_headers = |row: &[SourceCell<'_>]| {
        !row.is_empty()
            && row
                .iter()
                .all(|cell| cell.element.value().name() == "th" && cell.placed.row_span > 1)
    };
    only_row_headers(&rows[index])
        && !ends_here[index]
        && rows
            .get(index + 1)
            .is_some_and(|next| !only_row_headers(next))
}

/// One cell with its text, its runs and, when it is rich, its structure.
fn table_cell(
    cell: &ElementRef<'_>,
    placed: Placed,
    in_head: bool,
    source: &pb::CollectorSource,
) -> pb::TableCell {
    // The flat walk is the cell's text, unchanged; a rich cell's structure
    // rides beside it on `blocks`.
    let (text, spans) = cell_inline(cell);
    let blocks = if is_rich_cell(cell) {
        cell_blocks(cell, source)
    } else {
        Vec::new()
    };
    pb::TableCell {
        column_index: placed.column,
        text,
        column_span: placed.column_span,
        row_span: placed.row_span,
        is_header: in_head || cell.value().name() == "th",
        spans,
        align: attr_alignment(cell, "align") as i32,
        valign: attr_alignment(cell, "valign") as i32,
        blocks,
    }
}

/// A `colspan` or `rowspan` the way HTML reads a non-negative integer: the
/// leading digits, whatever follows them. `None` when there are none.
fn span_attr(cell: &ElementRef<'_>, name: &str) -> Option<u32> {
    let value = cell.attr(name)?.trim_start();
    let value = value.strip_prefix('+').unwrap_or(value);
    let digits = value
        .find(|c: char| !c.is_ascii_digit())
        .map_or(value, |end| &value[..end]);
    // Digits alone fail to parse only when they exceed the type.
    (!digits.is_empty()).then(|| digits.parse().unwrap_or(u32::MAX))
}

/// A `<table>` nested in a cell, in the wire's own row shape.
pub(super) fn cell_table(table: &ElementRef<'_>, source: &pb::CollectorSource) -> pb::CellTable {
    let caption = child_element(table, "caption")
        .map(|caption| collapse(&text_of(&caption)))
        .filter(|caption| !caption.is_empty());
    pb::CellTable {
        rows: table_rows(table, source),
        caption,
    }
}
