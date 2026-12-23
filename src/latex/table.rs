// SPDX-License-Identifier: Apache-2.0

//! LaTeX `tabular` column specification and row builder helpers.

use crate::parse::{Emitter, ParseError, Table};
use crate::proto::v1 as pb;
use crate::spans::Inline;

use super::flatten::{flatten_into, flatten_macro, flatten_nodes};
use super::macros::Macros;
use super::parser::Node;
use super::vocab::{is_table_color, is_table_rule};

/// Emit a `tabular` environment's `TableStart`, `TableRow`, and `TableEnd` events.
pub(super) fn emit_tabular(
    emitter: &mut Emitter<'_>,
    macros: &Macros,
    float_anchor: &mut Option<String>,
    body: &[Node],
) -> Result<(), ParseError> {
    let mut columns = Vec::new();
    let cells_start = body
        .iter()
        .position(|node| !matches!(node, Node::Text(text) if text.trim().is_empty()))
        .map_or(0, |first| match body.get(first) {
            Some(Node::Group(spec)) => {
                columns = column_specs(spec);
                first + 1
            }
            _ => first,
        });

    emitter.table_start(Table {
        columns,
        anchor_id: float_anchor.take(),
        ..Table::default()
    })?;
    let mut row = RowBuilder::default();
    for node in &body[cells_start..] {
        match node {
            Node::Text(text) => push_cell_text(&mut row, text),
            Node::Macro {
                name,
                opt,
                opt2,
                args,
                raw_args,
            } => match name.as_str() {
                "\\" => {
                    if let Some(cells) = row.take_row() {
                        emitter.table_row(false, cells)?;
                    }
                }
                "multicolumn" if !macros.overrides(name) => {
                    apply_span(&mut row.spans.0, args, macros, &mut row.cell);
                }
                "multirow" if !macros.overrides(name) => {
                    apply_span(&mut row.spans.1, args, macros, &mut row.cell);
                }
                _ if (is_table_rule(name) || is_table_color(name)) && !macros.overrides(name) => {}
                _ => flatten_macro(
                    name,
                    opt.as_deref(),
                    opt2.as_deref(),
                    args,
                    raw_args,
                    macros,
                    0,
                    &mut row.cell,
                ),
            },
            other => {
                flatten_into(std::slice::from_ref(other), macros, 0, &mut row.cell);
            }
        }
    }
    if let Some(cells) = row.take_row() {
        emitter.table_row(false, cells)?;
    }
    emitter.table_end()
}

fn push_cell_text(row: &mut RowBuilder, text: &str) {
    if text.contains('&') {
        let mut parts = text.split('&');
        if let Some(first) = parts.next() {
            row.cell.push(first);
        }
        for part in parts {
            row.finish_cell();
            row.cell.push(part);
        }
    } else {
        row.cell.push(text);
    }
}

fn apply_span(span_slot: &mut u32, args: &[Vec<Node>], macros: &Macros, cell: &mut Inline) {
    if let Some(count) = args
        .first()
        .map(|arg| flatten_nodes(arg, macros))
        .and_then(|n| n.parse::<u32>().ok())
    {
        *span_slot = count.max(1);
    }
    if let Some(content) = args.get(2) {
        flatten_into(content, macros, 0, cell);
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

/// One `tabular` row being assembled.
#[derive(Default)]
struct RowBuilder {
    cell: Inline,
    spans: (u32, u32),
    column: u32,
    cells: Vec<pb::TableCell>,
}

impl RowBuilder {
    fn finish_cell(&mut self) {
        let (column_span, row_span) = self.spans;
        let column_span = column_span.max(1);
        self.spans = (1, 1);
        let (text, spans) = self.cell.take();
        self.cells.push(pb::TableCell {
            column_index: self.column,
            text,
            column_span,
            row_span: row_span.max(1),
            is_header: false,
            spans,
            ..pb::TableCell::default()
        });
        self.column += column_span;
    }

    fn take_row(&mut self) -> Option<Vec<pb::TableCell>> {
        if !self.cell.is_empty() || !self.cells.is_empty() {
            self.finish_cell();
        }
        self.column = 0;
        let cells = std::mem::take(&mut self.cells);
        if cells.iter().any(|cell| !cell.text.is_empty()) {
            Some(cells)
        } else {
            None
        }
    }
}
