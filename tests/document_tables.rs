// SPDX-License-Identifier: Apache-2.0

//! Table shapes in the Document that more than one format shares.

mod common;

use common::{client, document, parse_ok};
use grpc_markup::document::v1 as doc;
use grpc_markup::document_fold::integrity_errors;
use grpc_markup::proto::v1 as pb;

/// The first table of a parsed source.
async fn table(format: pb::MarkupFormat, source: &str) -> doc::TableData {
    let client = client().await;
    let options = pb::ParseOptions {
        format: format as i32,
        emit_document: true,
        ..pb::ParseOptions::default()
    };
    let events = parse_ok(&client, source, options).await;
    let document = document(&events).expect("the fold was requested");
    assert_eq!(integrity_errors(document), Vec::<String>::new());
    document.tables[0].data.clone().expect("a table has data")
}

/// Text, column header and row header of every cell, in source order.
fn headers(data: &doc::TableData) -> Vec<(&str, bool, bool)> {
    data.table_cells
        .iter()
        .map(|cell| (cell.text.as_str(), cell.column_header, cell.row_header))
        .collect()
}

const EXPECTED: [(&str, bool, bool); 4] = [
    ("Year", true, false),
    ("Sum", true, false),
    ("2025", false, true),
    ("7", false, false),
];

#[tokio::test]
async fn a_header_cell_among_data_cells_heads_its_row_in_html() {
    let html = "<table><tr><th>Year</th><th>Sum</th></tr><tr><th>2025</th><td>7</td></tr></table>";
    let data = table(pb::MarkupFormat::Html, html).await;
    assert_eq!(headers(&data), EXPECTED);
}

#[tokio::test]
async fn a_header_cell_among_data_cells_heads_its_row_in_asciidoc() {
    let source = "= T\n\n[%header]\n|===\n|Year |Sum\n\nh|2025 |7\n|===\n";
    let data = table(pb::MarkupFormat::Asciidoc, source).await;
    assert_eq!(headers(&data), EXPECTED);
    assert_eq!((data.num_rows, data.num_cols), (2, 2));
}

#[tokio::test]
async fn a_second_row_of_header_cells_heads_its_columns_too() {
    let source = "|===\n|Region 2+|Sales\n\nh|Name h|Q1 h|Q2\n\nh|North |1 |2\n|===\n";
    let data = table(pb::MarkupFormat::Asciidoc, source).await;
    assert_eq!(
        headers(&data),
        [
            ("Region", true, false),
            ("Sales", true, false),
            ("Name", true, false),
            ("Q1", true, false),
            ("Q2", true, false),
            ("North", false, true),
            ("1", false, false),
            ("2", false, false),
        ]
    );
}

#[tokio::test]
async fn a_header_cell_among_data_cells_heads_its_row_in_boxnote() {
    let cell = |kind: &str, text: &str| {
        format!(
            r#"{{"type":"{kind}","content":[{{"type":"paragraph","content":[{{"type":"text","text":"{text}"}}]}}]}}"#
        )
    };
    let row =
        |cells: [String; 2]| format!(r#"{{"type":"table_row","content":[{}]}}"#, cells.join(","));
    let source = format!(
        r#"{{"doc":{{"type":"doc","content":[{{"type":"table","content":[{},{}]}}]}}}}"#,
        row([cell("table_header", "Year"), cell("table_header", "Sum")]),
        row([cell("table_header", "2025"), cell("table_cell", "7")]),
    );
    let data = table(pb::MarkupFormat::Boxnote, &source).await;
    assert_eq!(headers(&data), EXPECTED);
}
