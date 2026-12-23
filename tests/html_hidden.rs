// SPDX-License-Identifier: Apache-2.0

//! What the HTML fold leaves out because the page hides it.

mod common;

use common::{client, images, options, parse_ok, status, table_rows, table_starts, text_blocks};
use grpc_markup::proto::v1 as pb;

const LEFT_OUT: &str = "hidden HTML elements left out";
const PAGE_SHOWN: &str = "a hidden html or body element was read as shown";

/// The text blocks of a page, and how often `message` was warned about.
async fn read(html: &str, message: &str) -> (Vec<String>, u64) {
    let client = client().await;
    let events = parse_ok(&client, html, options(pb::MarkupFormat::Html)).await;
    let blocks = text_blocks(&events);
    let blocks = blocks.iter().map(|block| block.text.clone()).collect();
    let warned = status(&events).warnings.iter();
    let count = warned
        .filter(|warning| warning.message == message)
        .map(|warning| warning.count)
        .sum();
    (blocks, count)
}

#[tokio::test]
async fn hidden_elements_are_left_out_and_counted() {
    let html = r#"<body><p>seen</p><p hidden>one</p><pre hidden><code>two</code></pre>
<div style="color:red; DISPLAY : none !important"><h2>three</h2><img src="t.gif" alt="t"></div>
<span style="visibility:hidden">four</span><p hidden></p>
<p hidden="until-found">found by search</p><p style="display:block">shown</p></body>"#;
    let (blocks, left_out) = read(html, LEFT_OUT).await;
    assert_eq!(blocks, ["seen", "found by search", "shown"]);
    assert_eq!(left_out, 4, "an empty element is no loss");
    let client = client().await;
    let events = parse_ok(&client, html, options(pb::MarkupFormat::Html)).await;
    assert!(images(&events).is_empty());
}

#[tokio::test]
async fn a_later_declaration_shows_an_element_again() {
    let html = r#"<p style="display:none; display:block">one</p>
<p style="visibility:hidden; visibility:visible">two</p>
<p hidden style="display:block">three</p>
<p style="display:block !important; display:none">four</p>
<p style="background:url('a;display:none')">five</p>
<p style="display:none; display:nonsense">hidden</p>"#;
    let (blocks, left_out) = read(html, LEFT_OUT).await;
    assert_eq!(blocks, ["one", "two", "three", "four", "five"]);
    assert_eq!(left_out, 1);
}

#[tokio::test]
async fn a_visible_part_of_an_invisible_element_is_kept() {
    let html = r#"<div style="visibility:hidden">gone <b>too</b>
<p style="visibility:visible">kept <i style="visibility:hidden">not this</i></p>
<p style="visibility:inherit">gone</p></div>
<div style="display:none"><p style="display:block; visibility:visible">gone</p></div>"#;
    let (blocks, left_out) = read(html, LEFT_OUT).await;
    assert_eq!(blocks, ["kept"]);
    assert_eq!(left_out, 3);
}

#[tokio::test]
async fn an_invisible_cell_keeps_its_column_and_a_removed_one_does_not() {
    let client = client().await;
    let html = r#"<table><tr><td>a</td><td style="visibility:hidden">b</td><td>c</td></tr>
<tr><td>d</td><td style="display:none">e</td><td>f</td></tr></table>
<table style="visibility:hidden"><tr><td>g</td></tr></table>"#;
    let events = parse_ok(&client, html, options(pb::MarkupFormat::Html)).await;
    let rows: Vec<Vec<(u32, &str)>> = table_rows(&events)
        .iter()
        .map(|row| {
            row.cells
                .iter()
                .map(|cell| (cell.column_index, cell.text.as_str()))
                .collect()
        })
        .collect();
    assert_eq!(
        rows,
        [vec![(0, "a"), (1, ""), (2, "c")], vec![(0, "d"), (1, "f")]]
    );
    assert_eq!(table_starts(&events).len(), 1, "a hidden table is no table");
}

#[tokio::test]
async fn a_table_hidden_around_a_visible_cell_stays() {
    let client = client().await;
    let html = r#"<table style="visibility:hidden"><tr><td>a</td><td><table><tr>
<td style="visibility:visible">b</td></tr></table></td></tr></table>"#;
    let events = parse_ok(&client, html, options(pb::MarkupFormat::Html)).await;
    let cells = &table_rows(&events)[0].cells;
    assert_eq!((cells[0].text.as_str(), cells[1].text.as_str()), ("", "b"));
}

#[tokio::test]
async fn every_kind_of_hidden_picture_is_counted() {
    for picture in [
        r#"<img hidden src="x.png">"#,
        r#"<svg hidden width="100" height="100"><image href="x.png" width="100" height="100"/></svg>"#,
        r#"<div hidden><svg width="99" height="99"><path d="M0 0L9 9"/></svg></div>"#,
        r#"<object style="display:none" type="image/png" data="x.png"></object>"#,
        r#"<embed style="visibility:hidden" type="image/png" src="x.png">"#,
    ] {
        let (blocks, left_out) = read(picture, LEFT_OUT).await;
        assert_eq!((blocks.len(), left_out), (0, 1), "{picture}");
    }
    let script = "<div hidden><script>run()</script></div>";
    assert_eq!(read(script, LEFT_OUT).await.1, 0);
}

#[tokio::test]
async fn a_hidden_page_is_read_and_reported() {
    // Pages hide themselves until a script has run.
    for html in [
        r#"<html hidden><body><p>text</p></body></html>"#,
        r#"<body style="display:none"><p>text</p></body>"#,
        r#"<body style="visibility:hidden"><p>text</p></body>"#,
    ] {
        assert_eq!(
            read(html, PAGE_SHOWN).await,
            (vec!["text".to_owned()], 1),
            "{html}"
        );
        assert_eq!(read(html, LEFT_OUT).await.1, 0, "{html}");
    }
}
