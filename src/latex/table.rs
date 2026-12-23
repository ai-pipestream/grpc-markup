// SPDX-License-Identifier: Apache-2.0

//! LaTeX `tabular` column specification and row builder helpers.

use crate::parse::{Cancel, Emitter, ParseError, Table};
use crate::proto::v1 as pb;
use crate::spans::Inline;
use crate::table_spans::{MAX_CARRIED_SPANS, MAX_COLSPAN, MAX_ROWSPAN};

use super::flatten::{flatten_into, flatten_macro, flatten_nodes};
use super::macros::Macros;
use super::parser::{Node, Parser};

/// Emit the `TableStart`, `TableRow`, and `TableEnd` events of one table.
/// `table` carries what the float around it knows: caption and anchor.
pub(super) fn emit_tabular(
    emitter: &mut Emitter<'_>,
    macros: &Macros,
    mut table: Table,
    body: &[Node],
) -> Result<(), ParseError> {
    let cells_start = body
        .iter()
        .position(|node| !matches!(node, Node::Text(text) if text.trim().is_empty()))
        .map_or(0, |first| match body.get(first) {
            Some(Node::Group(spec)) => {
                table.columns = column_specs(spec);
                first + 1
            }
            _ => first,
        });
    emitter.table_start(table)?;
    let mut grid = GridBuilder::default();
    read_rows(macros, &mut grid, &body[cells_start..]);
    grid.end_row();
    for cells in grid.rows {
        emitter.table_row(false, cells)?;
    }
    emitter.table_end()
}

/// Read the cells of `nodes` into `grid`.
fn read_rows(macros: &Macros, grid: &mut GridBuilder, nodes: &[Node]) {
    for node in nodes {
        match node {
            Node::Tab => grid.finish_cell(),
            Node::Text(text) => grid.cell.push(text),
            Node::Macro {
                name,
                opt,
                opt2,
                args,
                raw_args,
            } => match name.as_str() {
                _ if macros.overrides(name) => {
                    // The definition may hold tabs and row ends.
                    if let Some(expanded) = macros.enter_expansion(name, raw_args) {
                        let inner = Parser::with_custom(&expanded, Cancel::default(), &macros.defs)
                            .nodes(None);
                        read_rows(macros, grid, &inner);
                        macros.exit_expansion(name);
                    }
                }
                "\\" | "tabularnewline" => grid.end_row(),
                "multicolumn" | "multirow" => grid.apply_span(name, args, macros),
                _ => flatten_macro(
                    name,
                    opt.as_deref(),
                    opt2.as_deref(),
                    args,
                    raw_args,
                    macros,
                    0,
                    &mut grid.cell,
                ),
            },
            other => {
                flatten_into(std::slice::from_ref(other), macros, 0, &mut grid.cell);
            }
        }
    }
}

/// The column geometry a `tabular` preamble declares, one entry per
/// column. Rules (`|`), spacing (`@{...}`) and cell decorators (`>{...}`)
/// are not columns and are skipped.
pub(super) fn column_specs(spec: &[Node]) -> Vec<pb::ColumnSpec> {
    let text = spec_text(spec);
    let mut columns = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let align = match c {
            'l' => pb::Alignment::Left,
            'c' => pb::Alignment::Center,
            'r' => pb::Alignment::Right,
            'p' | 'm' | 'b' => pb::Alignment::Justify,
            '@' | '>' | '<' | '!' => {
                braced(&mut chars);
                continue;
            }
            _ => continue,
        };
        let width = matches!(c, 'p' | 'm' | 'b')
            .then(|| braced(&mut chars))
            .flatten();
        columns.push(pb::ColumnSpec {
            align: align as i32,
            valign: match c {
                'm' => pb::Alignment::Middle as i32,
                'b' => pb::Alignment::Bottom as i32,
                'p' => pb::Alignment::Top as i32,
                _ => pb::Alignment::Unspecified as i32,
            },
            width,
        });
    }
    columns
}

fn braced(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<String> {
    if chars.peek() != Some(&'{') {
        return None;
    }
    chars.next();
    let mut depth = 1usize;
    let mut out = String::new();
    for c in chars.by_ref() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        out.push(c);
    }
    Some(out).filter(|text| !text.is_empty())
}

fn spec_text(nodes: &[Node]) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            Node::Text(text) => out.push_str(text),
            Node::Group(inner) => {
                out.push('{');
                out.push_str(&spec_text(inner));
                out.push('}');
            }
            Node::Macro { name, .. } => {
                out.push('\\');
                out.push_str(name);
            }
            _ => {}
        }
    }
    out
}

/// The rows of one table, the last of them being assembled.
#[derive(Default)]
struct GridBuilder {
    cell: Inline,
    /// Columns and rows the current cell spans; zero when it says nothing.
    spans: (u32, u32),
    column: u32,
    cells: Vec<pb::TableCell>,
    rows: Vec<Vec<pb::TableCell>>,
    /// Cells ended in this row, placeholders included.
    ended: u32,
    /// Cells that span down past their own row.
    lanes: Vec<Lane>,
}

/// A cell that spans down over later rows.
struct Lane {
    /// First column covered.
    start: u32,
    /// One past the last column covered.
    end: u32,
    /// First row no longer covered.
    until: usize,
    /// Where the cell is: row, and place in the row.
    cell: (usize, usize),
}

impl GridBuilder {
    /// Read a `\multicolumn` or `\multirow`, one inside the other included.
    fn apply_span(&mut self, name: &str, args: &[Vec<Node>], macros: &Macros) {
        let count = args
            .first()
            .map(|arg| flatten_nodes(arg, macros))
            .and_then(|count| count.trim().parse::<u32>().ok())
            .unwrap_or(1);
        if name == "multicolumn" {
            self.spans.0 = count.clamp(1, MAX_COLSPAN);
        } else {
            self.spans.1 = count.clamp(1, MAX_ROWSPAN);
        }
        for node in args.get(2).map(Vec::as_slice).unwrap_or_default() {
            match node {
                Node::Macro { name, args, .. }
                    if matches!(name.as_str(), "multicolumn" | "multirow")
                        && !macros.overrides(name) =>
                {
                    self.apply_span(name, args, macros);
                }
                _ => flatten_into(std::slice::from_ref(node), macros, 0, &mut self.cell),
            }
        }
    }

    fn finish_cell(&mut self) {
        let column_span = self.spans.0.max(1);
        let row_span = self.spans.1.max(1);
        self.spans = (0, 0);
        self.ended += 1;
        let (text, spans) = self.cell.take();
        let start = self.column;
        let end = start.saturating_add(column_span);
        self.column = end;
        let row = self.rows.len();
        if text.is_empty() && row_span == 1 && self.is_covered(start, end) {
            // LaTeX has the author write an empty cell under a `\multirow`.
            // The cell above already fills that place.
            return;
        }
        // A cell with text under a `\multirow` that states too many rows
        // prints where it stands, so the cell above ends before it.
        let rows = &mut self.rows;
        self.lanes.retain(|lane| {
            let hit = lane.cell.0 < row && lane.start < end && start < lane.end;
            if hit {
                let (above, place) = lane.cell;
                rows[above][place].row_span = u32::try_from(row - above).unwrap_or(1);
            }
            !hit
        });
        if row_span > 1 && self.lanes.len() < MAX_CARRIED_SPANS {
            self.lanes.push(Lane {
                start,
                end,
                until: row + row_span as usize,
                cell: (row, self.cells.len()),
            });
        }
        self.cells.push(pb::TableCell {
            column_index: start,
            text,
            column_span,
            row_span,
            is_header: false,
            spans,
            ..pb::TableCell::default()
        });
    }

    /// True when cells of earlier rows cover every column of `start..end`.
    fn is_covered(&self, start: u32, end: u32) -> bool {
        let row = self.rows.len();
        let mut at = start;
        while at < end {
            let Some(lane) = self
                .lanes
                .iter()
                .find(|lane| lane.cell.0 < row && (lane.start..lane.end).contains(&at))
            else {
                return false;
            };
            at = lane.end;
        }
        true
    }

    /// End the row. What follows the last row end is rules and blanks, not
    /// one more row.
    fn end_row(&mut self) {
        if !self.cell.is_empty() || self.ended > 0 || self.spans != (0, 0) {
            self.finish_cell();
        }
        self.column = 0;
        self.ended = 0;
        if self.cells.is_empty() {
            return;
        }
        self.rows.push(std::mem::take(&mut self.cells));
        let row = self.rows.len();
        self.lanes.retain(|lane| lane.until > row);
    }
}
