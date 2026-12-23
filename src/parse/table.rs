// SPDX-License-Identifier: Apache-2.0

//! The table events of the [`Emitter`]: start, rows, end.

use super::{Emitter, ParseError, Table};
use crate::proto::v1 as pb;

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
        self.open_table = Some((table_ref.clone(), 0, 0));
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

    /// Send one row of the open table.
    ///
    /// # Errors
    ///
    /// [`ParseError::ConsumerGone`] when the client stopped reading.
    pub fn table_row(
        &mut self,
        is_header: bool,
        mut cells: Vec<pb::TableCell>,
    ) -> Result<(), ParseError> {
        if !self.emit_inline_spans {
            for cell in &mut cells {
                clear_cell_spans(cell);
            }
        }
        let (table_ref, row_index) = {
            let open = self
                .open_table
                .as_mut()
                .expect("table_row is only sent inside an open table");
            let row_index = open.1;
            open.1 += 1;
            // The widest row after span expansion, for the closing event.
            let row_width = cells
                .last()
                .map_or(0, |cell| cell.column_index + cell.column_span.max(1));
            open.2 = open.2.max(row_width);
            (open.0.clone(), row_index)
        };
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
        let (table_ref, row_count, column_count) = self
            .open_table
            .take()
            .expect("table_end closes an open table");
        self.send(pb::parse_markup_response::Event::TableEnd(pb::TableEnd {
            table_ref,
            row_count,
            column_count,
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
