// SPDX-License-Identifier: Apache-2.0

//! Tables of the HTML fold: the grid, the column geometry and the cells.

use scraper::ElementRef;

use super::cell::{cell_blocks, cell_inline, is_rich_cell};
use super::{child_element, collapse, text_of};
use crate::proto::v1 as pb;
use crate::table_spans::{Asked, SpanTracker};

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

/// The rows of one `<table>`, in DOM order with `thead`/`tbody`/`tfoot`
/// unwrapped, header cells and rows flagged, and `rowspan` / `colspan`
/// applied through an occupancy grid.
///
/// `table_ref` stays empty on the result: the emitter stamps the identity
/// of a streamed table, and a table nested in a cell has no stream
/// identity of its own.
pub(super) fn table_rows(
    element: &ElementRef<'_>,
    source: &pb::CollectorSource,
) -> Vec<pb::TableRow> {
    let mut rows: Vec<ElementRef<'_>> = Vec::new();
    for child in element.child_elements() {
        match child.value().name() {
            "tr" => rows.push(child),
            "thead" | "tbody" | "tfoot" => {
                rows.extend(
                    child
                        .child_elements()
                        .filter(|row| row.value().name() == "tr"),
                );
            }
            _ => {}
        }
    }

    // The spans are placed as lanes, so the cost is proportional to the
    // cells and never to the area a hostile `rowspan` times `colspan`
    // claims; the table model's own limits are applied there too.
    let mut tracker = SpanTracker::new(rows.len());
    let mut out = Vec::new();
    for (row_index, row) in rows.iter().enumerate() {
        let row_index = u32::try_from(row_index).unwrap_or(u32::MAX);
        tracker.begin_row(row_index);
        let in_head = row
            .parent()
            .and_then(ElementRef::wrap)
            .is_some_and(|parent| parent.value().name() == "thead");
        let mut cells = Vec::new();
        let mut all_headers = true;
        for cell in row.child_elements() {
            let cell_name = cell.value().name();
            if cell_name != "td" && cell_name != "th" {
                continue;
            }
            let span = |attr: &str| {
                cell.attr(attr)
                    .and_then(|value| value.trim().parse::<u32>().ok())
                    .unwrap_or(1)
            };
            let placed = tracker.place(Asked {
                column_span: span("colspan"),
                row_span: span("rowspan"),
            });
            let is_header = cell_name == "th" || in_head;
            all_headers &= is_header;
            // The flat walk is the cell's text, unchanged; a rich cell's
            // structure rides beside it on `blocks`.
            let (text, spans) = cell_inline(&cell);
            let blocks = if is_rich_cell(&cell) {
                cell_blocks(&cell, source)
            } else {
                Vec::new()
            };
            cells.push(pb::TableCell {
                column_index: placed.column,
                text,
                column_span: placed.column_span,
                row_span: placed.row_span,
                is_header,
                spans,
                align: attr_alignment(&cell, "align") as i32,
                valign: attr_alignment(&cell, "valign") as i32,
                blocks,
            });
        }
        tracker.end_row();
        if cells.is_empty() {
            continue;
        }
        out.push(pb::TableRow {
            table_ref: String::new(),
            row_index,
            is_header: all_headers,
            cells,
        });
    }
    out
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
