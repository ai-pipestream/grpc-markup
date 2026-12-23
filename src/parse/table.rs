// SPDX-License-Identifier: Apache-2.0

//! The table events of the [`Emitter`]: start, rows, end.

use super::{Emitter, ParseError, Table};
use crate::proto::v1 as pb;

/// The table between a `table_start` and its `table_end`.
#[derive(Debug, Default)]
pub(super) struct OpenTable {
    table_ref: String,
    rows_sent: u32,
    /// The index of the row after the last one sent.
    next_row: u32,
    /// The widest row after span expansion.
    widest: u32,
}

impl Emitter<'_> {
    /// Open a table, returning the `table_ref` its rows and end must carry.
    ///
    /// # Errors
    ///
    /// [`ParseError::ConsumerGone`] when the client stopped reading.
    pub fn table_start(&mut self, table: Table) -> Result<String, ParseError> {
        let table_ref = format!("t{}", self.tables_opened);
        self.tables_opened += 1;
        let index = self.next_index();
        self.counts.tables += 1;
        self.open_table = Some(OpenTable {
            table_ref: table_ref.clone(),
            ..OpenTable::default()
        });
        self.send(pb::parse_markup_response::Event::TableStart(
            pb::TableStart {
                index,
                table_ref: table_ref.clone(),
                caption: table.caption,
                source_line: table.source_line,
                source: Some(self.source.clone()),
                columns: table.columns,
                anchor_id: table.anchor_id,
            },
        ))?;
        Ok(table_ref)
    }

    /// Send the next row of the open table.
    ///
    /// # Errors
    ///
    /// [`ParseError::ConsumerGone`] when the client stopped reading.
    pub fn table_row(
        &mut self,
        is_header: bool,
        cells: Vec<pb::TableCell>,
    ) -> Result<(), ParseError> {
        let next = self.open_table.as_ref().map_or(0, |open| open.next_row);
        self.table_row_at(next, is_header, cells)
    }

    /// Send the row at `row_index` of the open table. An index past the
    /// next one says that the rows between hold no cells of their own.
    ///
    /// # Errors
    ///
    /// [`ParseError::ConsumerGone`] when the client stopped reading.
    pub fn table_row_at(
        &mut self,
        row_index: u32,
        is_header: bool,
        mut cells: Vec<pb::TableCell>,
    ) -> Result<(), ParseError> {
        if !self.emit_inline_spans {
            for cell in &mut cells {
                clear_cell_spans(cell);
            }
        }
        let open = self
            .open_table
            .as_mut()
            .expect("table_row is only sent inside an open table");
        debug_assert!(row_index >= open.next_row, "rows are sent in order");
        open.next_row = row_index + 1;
        open.rows_sent += 1;
        // The widest row after span expansion, for the closing event.
        let row_width = cells
            .last()
            .map_or(0, |cell| cell.column_index + cell.column_span.max(1));
        open.widest = open.widest.max(row_width);
        let table_ref = open.table_ref.clone();
        self.counts.table_rows += 1;
        self.send(pb::parse_markup_response::Event::TableRow(pb::TableRow {
            table_ref,
            row_index,
            is_header,
            cells,
        }))
    }

    /// Close the open table, reporting its row and column counts.
    ///
    /// # Errors
    ///
    /// [`ParseError::ConsumerGone`] when the client stopped reading.
    pub fn table_end(&mut self) -> Result<(), ParseError> {
        let open = self
            .open_table
            .take()
            .expect("table_end closes an open table");
        self.send(pb::parse_markup_response::Event::TableEnd(pb::TableEnd {
            table_ref: open.table_ref,
            row_count: open.rows_sent,
            column_count: open.widest,
        }))
    }
}

/// Drop a cell's runs when the request asked for a flat stream — the runs
/// inside its cell blocks go with them, nested tables included.
fn clear_cell_spans(cell: &mut pb::TableCell) {
    cell.spans.clear();
    for block in &mut cell.blocks {
        match block.kind.as_mut() {
            Some(pb::cell_block::Kind::Text(text)) => text.spans.clear(),
            Some(pb::cell_block::Kind::Table(table)) => {
                for row in &mut table.rows {
                    for cell in &mut row.cells {
                        clear_cell_spans(cell);
                    }
                }
            }
            Some(pb::cell_block::Kind::Image(_)) | None => {}
        }
    }
}
