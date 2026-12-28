// SPDX-License-Identifier: Apache-2.0

//! The grid of an HTML table: row groups, spans, and rows without cells.

mod common;

use common::{client, document, options, parse_ok, table_rows, table_starts};
use grpc_markup::document_fold::integrity_errors;
use grpc_markup::proto::v1 as pb;

/// Options that also ask for the Document.
fn with_document() -> pb::ParseOptions {
    pb::ParseOptions {
        emit_document: true,
        ..options(pb::MarkupFormat::Html)
    }
}

/// The dense grid of the first table, a spanning cell at each place it covers.
async fn grid(html: &str) -> Vec<Vec<String>> {
    let client = client().await;
    let events = parse_ok(&client, html, with_document()).await;
    assert!(
        table_rows(&events).iter().all(|row| !row.cells.is_empty()),
        "a streamed row always has cells"
    );
    let document = document(&events).expect("the fold was requested");
    assert_eq!(integrity_errors(document), Vec::<String>::new());
    let data = document.tables[0].data.as_ref().unwrap();
    assert_eq!(data.num_rows as usize, data.grid.len());
    data.grid
        .iter()
        .map(|row| row.cells.iter().map(|cell| cell.text.clone()).collect())
        .collect()
}

#[tokio::test]
async fn an_empty_row_counts_only_where_a_rowspan_covers_it() {
    assert_eq!(
        grid(
            r#"<table><tr></tr><tr><td rowspan="2">a</td><td>b</td></tr><tr></tr>
               <tr><td>c</td><td>d</td></tr><tr></tr><tr><td>e</td><td>f</td></tr></table>"#
        )
        .await,
        [["a", "b"], ["a", ""], ["c", "d"], ["e", "f"]]
    );
    assert_eq!(
        grid(
            r#"<table><tr><td><table><tr><td rowspan="3">a</td></tr><tr></tr><tr></tr>
               <tr><td>b</td></tr></table></td></tr></table>"#
        )
        .await,
        [["a"], ["a"], ["a"], ["b"]],
        "a nested table follows the same rule"
    );
}

#[tokio::test]
async fn a_row_header_alone_on_its_row_joins_the_first_row_it_heads() {
    let html = r#"<table><tr><th>Year</th><th>Half</th><th>Sum</th></tr>
<tr><th rowspan="6">2025</th><th rowspan="3">H1</th></tr>
<tr><td>1</td></tr><tr><td>2</td></tr>
<tr><th rowspan="3">H2</th></tr>
<tr><td>3</td></tr><tr><td>4</td></tr></table>"#;
    assert_eq!(
        grid(html).await,
        [
            ["Year", "Half", "Sum"],
            ["2025", "H1", "1"],
            ["2025", "H1", "2"],
            ["2025", "H2", "3"],
            ["2025", "H2", "4"],
        ]
    );
    let client = client().await;
    let events = parse_ok(&client, html, with_document()).await;
    let data = document(&events).unwrap().tables[0].data.as_ref().unwrap();
    let year = &data.table_cells[0];
    let first = &data.table_cells[3];
    assert_eq!((first.text.as_str(), first.row_span), ("2025", 4));
    assert!(year.column_header && !year.row_header);
    assert!(
        first.row_header && !first.column_header,
        "a th beside data cells heads its row"
    );
}

#[tokio::test]
async fn a_row_header_keeps_its_row_when_joining_would_move_a_cell() {
    // `a` ends where the row header starts, so `c` belongs in column 0.
    assert_eq!(
        grid(
            r#"<table><tr><td rowspan="2">a</td></tr><tr><th rowspan="2">H</th></tr>
               <tr><td>c</td></tr></table>"#
        )
        .await,
        [["a", ""], ["a", "H"], ["c", "H"]]
    );
    // Of two row headers in a row only the last one joins the data.
    assert_eq!(
        grid(
            r#"<table><tr><th rowspan="3">x</th></tr><tr><th rowspan="2">y</th></tr>
               <tr><td>z</td></tr></table>"#
        )
        .await,
        [["x", "", ""], ["x", "y", "z"]]
    );
}

#[tokio::test]
async fn a_rowspan_ends_with_its_row_group() {
    assert_eq!(
        grid(
            r#"<table><thead><tr><th rowspan="3">A</th><th>B</th></tr></thead>
               <tbody><tr><td rowspan="0">c</td><td>d</td></tr><tr><td>e</td></tr></tbody>
               <tbody><tr><td>f</td><td>g</td></tr></tbody></table>"#
        )
        .await,
        [["A", "B"], ["c", "d"], ["c", "e"], ["f", "g"]],
        "rowspan=0 runs to the end of the group"
    );
}

#[tokio::test]
async fn a_tfoot_is_the_end_of_the_table_wherever_it_is_written() {
    assert_eq!(
        grid(
            "<table><thead><tr><th>h</th></tr></thead><tfoot><tr><td>sum</td></tr></tfoot>\
             <tbody><tr><td>row</td></tr></tbody></table>"
        )
        .await,
        [["h"], ["row"], ["sum"]]
    );
}

#[tokio::test]
async fn a_span_reads_its_leading_digits() {
    assert_eq!(
        grid(
            r#"<table><tr><td colspan=" 2px">a</td><td colspan="x">b</td><td colspan="0">c</td></tr>
               <tr><td rowspan="99999999999999">d</td><td>e</td></tr><tr><td>f</td></tr></table>"#
        )
        .await,
        [["a", "a", "b", "c"], ["d", "e", "", ""], ["d", "f", "", ""]]
    );
}

#[tokio::test]
async fn covered_rows_at_the_end_of_a_table_count() {
    let html = r#"<table><tr><td rowspan="3">a</td></tr><tr></tr><tr></tr></table>"#;
    assert_eq!(grid(html).await, [["a"], ["a"], ["a"]]);
    let nested = format!("<table><tr><td>{html}</td></tr></table>");
    let client = client().await;
    let events = parse_ok(&client, &nested, with_document()).await;
    let document = document(&events).expect("the fold was requested");
    let inner = document
        .tables
        .iter()
        .map(|table| table.data.as_ref().unwrap());
    let inner = inner.map(|data| data.num_rows).max();
    assert_eq!(inner, Some(3), "in a nested table too");
    assert_eq!(
        grid(
            r#"<table><tbody><tr><td rowspan="0">a</td><td>b</td></tr><tr></tr></tbody>
                <tfoot><tr><td>c</td><td>d</td></tr></tfoot></table>"#
        )
        .await,
        [["a", "b"], ["a", ""], ["c", "d"]],
        "and before the next row group"
    );
    assert_eq!(
        grid(r#"<table><tr><td rowspan="9">a</td></tr><tr></tr></table>"#).await,
        [["a"], ["a"]],
        "but never more rows than the source has"
    );
}

#[tokio::test]
async fn the_first_thead_starts_the_table_wherever_it_is_written() {
    assert_eq!(
        grid(
            "<table><tfoot><tr><td>f1</td></tr></tfoot><tbody><tr><td>b1</td></tr></tbody>\
             <thead><tr><th>h1</th></tr></thead><tfoot><tr><td>f2</td></tr></tfoot>\
             <thead><tr><th>h2</th></tr></thead><tbody><tr><td>b2</td></tr></tbody></table>"
        )
        .await,
        [["h1"], ["b1"], ["f2"], ["h2"], ["b2"], ["f1"]],
        "a second one is a group like any other"
    );
}

/// Issue #6334 / #6333: HTML allows the end tags of `thead`, `tbody`,
/// `tfoot` and `colgroup` to be omitted. The next group must stay a
/// sibling, not nest inside the last cell of the previous one.
#[tokio::test]
async fn issue_6334_omitted_table_group_end_tags_keep_every_row() {
    let omitted = "<table><thead><tr><th>Color<th>Hex<tbody><tr><td>White<td>#fff<tr><td>Blue<td>#00f</table>";
    let explicit = "<table><thead><tr><th>Color</th><th>Hex</th></tr></thead>\
                    <tbody><tr><td>White</td><td>#fff</td></tr><tr><td>Blue</td><td>#00f</td></tr></tbody></table>";
    let expected = [["Color", "Hex"], ["White", "#fff"], ["Blue", "#00f"]];
    assert_eq!(grid(omitted).await, expected);
    assert_eq!(grid(explicit).await, expected);

    let client = client().await;
    let events = parse_ok(&client, omitted, with_document()).await;
    let streamed = table_rows(&events);
    assert_eq!(streamed.len(), 3);
    assert!(streamed[0].is_header, "thead cells stay header cells");
    assert!(!streamed[1].is_header);
    assert!(!streamed[2].is_header);
    assert!(streamed[0].cells.iter().all(|cell| cell.is_header));
    assert!(streamed[1].cells.iter().all(|cell| !cell.is_header));

    for (html, expected) in [
        (
            "<table><thead><tr><th>Heading<tbody><tr><td>Body</table>",
            vec![vec!["Heading"], vec!["Body"]],
        ),
        (
            "<table><THEAD><tr><th>Heading<TBODY><tr><td>Body</table>",
            vec![vec!["Heading"], vec!["Body"]],
        ),
        (
            "<table><tbody><tr><td>Body<tbody><tr><td>Body</table>",
            vec![vec!["Body"], vec!["Body"]],
        ),
        (
            "<table><tbody><tr><td>Body<tfoot><tr><td>Total</table>",
            vec![vec!["Body"], vec!["Total"]],
        ),
        (
            "<table><thead><tr><th>H<tbody><tr><td>B<tfoot><tr><td>F</table>",
            vec![vec!["H"], vec!["B"], vec!["F"]],
        ),
    ] {
        assert_eq!(grid(html).await, expected, "{html}");
    }

    for html in [
        "<table><colgroup><col><tr><td>A</table>",
        "<table><colgroup><col><thead><tr><th>A</table>",
        "<table><colgroup><col><tbody><tr><td>A</table>",
        "<table><colgroup><col><tfoot><tr><td>A</table>",
        "<table><colgroup><col><colgroup><col></colgroup><tr><td>A</table>",
    ] {
        assert_eq!(grid(html).await, [["A"]], "{html}");
    }

    let nested = "<table><tbody><tr><td>Outer\
                  <table><thead><tr><th>Inner<tbody><tr><td>Value</table>\
                  <tr><td>Tail</table>";
    let events = parse_ok(&client, nested, with_document()).await;
    let folded = document(&events).expect("the fold was requested");
    assert_eq!(integrity_errors(folded), Vec::<String>::new());
    let grids: Vec<Vec<Vec<String>>> = folded
        .tables
        .iter()
        .map(|table| {
            table
                .data
                .as_ref()
                .unwrap()
                .grid
                .iter()
                .map(|row| row.cells.iter().map(|cell| cell.text.clone()).collect())
                .collect()
        })
        .collect();
    assert!(
        grids.iter().any(|grid| grid == &[["Inner"], ["Value"]]),
        "the nested table keeps its own groups: {grids:?}"
    );
    assert!(
        grids.iter().any(|grid| grid
            .iter()
            .any(|row| row.iter().any(|cell| cell.contains("Tail")))),
        "the outer table keeps the row after the nested table: {grids:?}"
    );

    let geometry = "<table><colgroup><col align=\"left\"><col align=\"right\" width=\"40%\">\
                    <thead><tr><th>H1<th>H2<tbody><tr><td>a<td>b</table>";
    let events = parse_ok(&client, geometry, with_document()).await;
    assert_eq!(grid(geometry).await, [["H1", "H2"], ["a", "b"]]);
    let start = table_starts(&events)[0];
    assert_eq!(
        start
            .columns
            .iter()
            .map(|column| column.align)
            .collect::<Vec<_>>(),
        vec![pb::Alignment::Left as i32, pb::Alignment::Right as i32],
        "an omitted colgroup end tag still yields column geometry"
    );
    assert_eq!(start.columns[1].width.as_deref(), Some("40%"));
}
