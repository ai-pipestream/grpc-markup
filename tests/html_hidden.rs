// SPDX-License-Identifier: Apache-2.0

//! What the HTML fold leaves out because the page hides it.

mod common;

use common::{
    client, images, info, meta_scalar, options, parse_ok, status, table_rows, table_starts,
    text_blocks,
};
use grpc_markup::proto::v1 as pb;

const LEFT_OUT: &str = "hidden HTML elements left out";
const PAGE_SHOWN: &str = "a hidden html, head or body element was read as shown";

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
async fn only_the_outermost_hidden_element_is_counted() {
    let html = r#"<p>seen</p><div style="visibility:hidden">outer
<div style="display:none">inner</div><p hidden>inner</p></div>"#;
    let (blocks, left_out) = read(html, LEFT_OUT).await;
    assert_eq!(blocks, ["seen"]);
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
        r#"<svg style="display:none" width="100" height="100"><image href="x.png" width="100" height="100"/></svg>"#,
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

#[tokio::test]
async fn a_hidden_head_keeps_the_title_and_the_metadata() {
    let html = r#"<html><head style="display:none"><title hidden>Name</title><meta hidden name="author" content="Ada"></head><body>text</body></html>"#;
    let client = client().await;
    let events = parse_ok(&client, html, options(pb::MarkupFormat::Html)).await;
    let info = info(&events);
    assert_eq!(info.title.as_deref(), Some("Name"));
    assert_eq!(meta_scalar(&info.metadata["meta.author"]), "Ada");
    let (blocks, shown) = read(html, PAGE_SHOWN).await;
    assert_eq!((blocks, shown), (vec!["text".to_owned()], 1));
}

#[tokio::test]
async fn a_skipped_element_is_reported_as_skipped_when_it_is_hidden_too() {
    let client = client().await;
    let mut reports = Vec::new();
    for hidden in ["", " hidden"] {
        let html = format!("<body><button{hidden}>press</button><p>text</p></body>");
        let events = parse_ok(&client, &html, options(pb::MarkupFormat::Html)).await;
        let warnings = &status(&events).warnings;
        assert!(!warnings.is_empty(), "{html}");
        reports.push(warnings.clone());
    }
    assert_eq!(reports[0], reports[1]);
    // In a hidden element too, which is a loss of its own when it holds text.
    for (around, text, hidden) in [("hidden", "", 0), (r#"style="display:none""#, "note", 1)] {
        let html = format!("<div {around}>{text}<button>press</button></div><p>text</p>");
        assert_eq!(
            read(&html, "HTML <button> text is not mapped and was left out").await,
            (vec!["text".to_owned()], 1)
        );
        assert_eq!(read(&html, LEFT_OUT).await.1, hidden);
    }
}

#[tokio::test]
async fn the_hidden_attribute_does_not_hide_a_drawing() {
    // The rule behind the attribute is one for HTML elements.
    let html = r#"<svg hidden width="99" height="99"><image href="x.png"/></svg>"#;
    let client = client().await;
    let events = parse_ok(&client, html, options(pb::MarkupFormat::Html)).await;
    assert_eq!(images(&events).len(), 1);
    assert_eq!(status(&events).warnings, []);
}

#[tokio::test]
async fn the_images_of_a_drawing_are_hidden_one_by_one() {
    let image = |style: &str| format!(r#"<image href="{style}.png" style="{style}"/>"#);
    let [shown, hidden, gone] = ["visibility:visible", "visibility:hidden", "display:none"];
    let client = client().await;
    for (outer, inner, expected, left_out) in [
        (hidden, image(shown), vec![format!("{shown}.png")], 0),
        (
            hidden,
            image(shown) + &image(""),
            vec![format!("{shown}.png")],
            1,
        ),
        (hidden, image(""), vec![], 1),
        (
            "",
            image(gone) + &image("color:red"),
            vec!["color:red.png".to_owned()],
            1,
        ),
        ("", image(hidden), vec![], 1),
        (
            "",
            format!("<g style='{gone}'>{}</g>", image(shown)),
            vec![],
            1,
        ),
    ] {
        let html = format!(r#"<p>t</p><svg width="99" height="99" style="{outer}">{inner}</svg>"#);
        let events = parse_ok(&client, &html, options(pb::MarkupFormat::Html)).await;
        let sources: Vec<String> = images(&events).iter().map(|i| i.src.clone()).collect();
        assert_eq!(sources, expected, "{html}");
        assert_eq!(read(&html, LEFT_OUT).await.1, left_out, "{html}");
    }
    let drawn = r#"<svg width="99" height="99" style="visibility:hidden"><g style="visibility:visible"><path d="M0 0"/></g></svg>"#;
    let events = parse_ok(&client, drawn, options(pb::MarkupFormat::Html)).await;
    assert_eq!(images(&events).len(), 1);
}

#[tokio::test]
async fn an_invisible_picture_or_table_keeps_its_place_between_two_words() {
    for (hidden, expected) in [
        (r#"<img src=i.png style="visibility:hidden">"#, "Alpha Beta"),
        (
            r#"<table style="visibility:hidden"><tr><td>x</table>"#,
            "Alpha Beta",
        ),
        (r#"<img src=i.png style="display:none">"#, "AlphaBeta"),
    ] {
        let html = format!("<div>Alpha{hidden}Beta</div>");
        let (blocks, left_out) = read(&html, LEFT_OUT).await;
        assert_eq!((blocks, left_out), (vec![expected.to_owned()], 1), "{html}");
    }
}
