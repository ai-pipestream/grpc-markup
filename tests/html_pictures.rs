// SPDX-License-Identifier: Apache-2.0

//! Pictures of the HTML fold and the captions that belong to them.

mod common;

use common::{
    blocks_labelled, client, document, images, options, parse_ok, spanned, status, table_rows,
    texts,
};
use grpc_markup::document::v1 as doc;
use grpc_markup::document_fold::integrity_errors;
use grpc_markup::proto::v1 as pb;

/// Options that also ask for the Document.
fn with_document() -> pb::ParseOptions {
    pb::ParseOptions {
        emit_document: true,
        ..options(pb::MarkupFormat::Html)
    }
}

/// The caption texts of each picture, through the refs.
fn picture_captions(document: &doc::Document) -> Vec<Vec<&str>> {
    document
        .pictures
        .iter()
        .map(|picture| {
            picture
                .captions
                .iter()
                .map(|caption| {
                    let index: usize = caption
                        .r#ref
                        .strip_prefix("#/texts/")
                        .and_then(|index| index.parse().ok())
                        .expect("a caption is a text item");
                    match document.texts[index].item.as_ref() {
                        Some(doc::base_text_item::Item::Text(text)) => {
                            text.base.as_ref().unwrap().text.as_str()
                        }
                        other => panic!("not a caption: {other:?}"),
                    }
                })
                .collect()
        })
        .collect()
}

#[tokio::test]
async fn the_alternative_text_captions_an_image_without_a_figcaption() {
    let client = client().await;
    let html = r#"<body><p>before</p><img src="a.png" alt="A  plain
image"><a href="https://example.com"><img src="b.png" alt="A linked image"></a>
<img src="c.png"><img src="d.png" alt=""></body>"#;
    let events = parse_ok(&client, html, with_document()).await;
    let document = document(&events).expect("the fold was requested");
    assert_eq!(integrity_errors(document), Vec::<String>::new());
    assert_eq!(
        picture_captions(document),
        [
            vec!["A plain image"],
            vec!["A linked image"],
            vec![],
            vec![]
        ]
    );
    let captions = blocks_labelled(&events, pb::BlockLabel::Caption);
    assert_eq!(
        captions[1].hyperlink.as_deref(),
        Some("https://example.com")
    );
    assert_eq!(
        document.pictures[0]
            .meta
            .as_ref()
            .unwrap()
            .alt_text
            .as_deref(),
        Some("A  plain\nimage"),
        "the alternative text itself stays as written"
    );
}

#[tokio::test]
async fn the_first_image_of_a_figure_takes_its_figcaption() {
    let client = client().await;
    let html = r#"<body><figure><figcaption>Above</figcaption>
<div><a href="/big"><img src="a.png" alt="alt a"></a></div><img src="b.png" alt="alt b">loose</figure>
<figure><figcaption> </figcaption><img src="c.png" alt="alt c"></figure>
<figure><p>no image</p><figcaption>Alone</figcaption></figure></body>"#;
    let events = parse_ok(&client, html, with_document()).await;
    let document = document(&events).expect("the fold was requested");
    assert_eq!(
        picture_captions(document),
        [vec!["Above"], vec!["alt b"], vec!["alt c"]]
    );
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Paragraph)),
        ["loose", "no image"],
        "text directly in a figure is kept"
    );
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Caption)),
        ["Above", "alt b", "alt c", "Alone"]
    );
}

#[tokio::test]
async fn an_image_in_a_cell_is_a_captioned_picture_of_that_cell() {
    let client = client().await;
    let html = r#"<table><tr><td>plain</td><td><p>see <a href="/duck"><img src="duck.png" alt="A duck"></a></p></td></tr>
<tr><td><ul><li>item <img src="i.png"></li></ul></td><td><img src="n.png"></td></tr></table>"#;
    let events = parse_ok(&client, html, with_document()).await;
    let document = document(&events).expect("the fold was requested");
    assert_eq!(integrity_errors(document), Vec::<String>::new());
    assert_eq!(
        document
            .pictures
            .iter()
            .map(|picture| picture.image.as_ref().unwrap().uri.as_str())
            .collect::<Vec<_>>(),
        ["duck.png", "i.png", "n.png"]
    );
    assert_eq!(picture_captions(document), [vec!["A duck"], vec![], vec![]]);
    assert_eq!(document.pictures[0].hyperlink.as_deref(), Some("/duck"));
    let cells = &document.tables[0].data.as_ref().unwrap().table_cells;
    assert_eq!(cells[1].text, "see", "the caption is not cell text");
    assert!(cells[0].r#ref.is_none() && cells[1].r#ref.is_some());
}

/// The blocks of the first cell, as `kind text`.
async fn cell_blocks(html: &str) -> Vec<String> {
    let client = client().await;
    let events = parse_ok(&client, html, options(pb::MarkupFormat::Html)).await;
    let cell = &table_rows(&events)[0].cells[0];
    cell.blocks
        .iter()
        .map(|block| match block.kind.as_ref().expect("a kind") {
            pb::cell_block::Kind::Text(text) => {
                format!("{} {}", text.label().as_str_name(), text.text)
                    .replace("BLOCK_LABEL_", "")
                    .to_lowercase()
            }
            pb::cell_block::Kind::Image(image) => format!("image {}", image.src),
            pb::cell_block::Kind::Table(_) => "table".to_owned(),
        })
        .collect()
}

#[tokio::test]
async fn a_picture_in_a_cell_splits_the_prose_around_it() {
    assert_eq!(
        cell_blocks(
            r#"<table><tr><td><p>before <img src="x.png" alt="X"> after</p></td></tr></table>"#
        )
        .await,
        [
            "paragraph before",
            "image x.png",
            "caption x",
            "paragraph after"
        ]
    );
    assert_eq!(
        cell_blocks(
            r#"<table><tr><td><ul><li>one <img src="x.png"> two<ul><li>in</li></ul>three</li>
               <li><img src="y.png">four</li></ul></td></tr></table>"#
        )
        .await,
        [
            "list_item one",
            "image x.png",
            "paragraph two",
            "list_item in",
            "paragraph three",
            "image y.png",
            "list_item four",
        ]
    );
    assert_eq!(
        cell_blocks(
            r#"<table><tr><td><h3>head <img src="x.png">line</h3><pre>a<b>b</b><img src="y.png">c</pre>
               <ul><p>loose <img src="z.png"></p></ul></td></tr></table>"#
        )
        .await,
        [
            "section_header head line",
            "image x.png",
            "code ab c",
            "image y.png",
            "paragraph loose",
            "image z.png",
        ]
    );
}

#[tokio::test]
async fn a_run_around_a_picture_in_a_cell_covers_the_text_on_both_sides() {
    let client = client().await;
    let html =
        r#"<table><tr><td><a href="/to">see <img src="x.png"> this</a> now</td></tr></table>"#;
    let events = parse_ok(&client, html, options(pb::MarkupFormat::Html)).await;
    let blocks = &table_rows(&events)[0].cells[0].blocks;
    let linked: Vec<(&str, String)> = blocks
        .iter()
        .filter_map(|block| match block.kind.as_ref() {
            Some(pb::cell_block::Kind::Text(text)) => Some(text),
            _ => None,
        })
        .map(|text| {
            assert_eq!(text.spans[0].hyperlink.as_deref(), Some("/to"));
            (text.text.as_str(), spanned(&text.text, &text.spans[0]))
        })
        .collect();
    assert_eq!(
        linked,
        [("see", "see".to_owned()), ("this now", "this".to_owned())]
    );
    assert!(matches!(
        blocks[1].kind.as_ref(),
        Some(pb::cell_block::Kind::Image(image)) if image.hyperlink.as_deref() == Some("/to")
    ));
}

#[tokio::test]
async fn a_figure_in_a_cell_follows_the_rule_of_a_figure_outside() {
    let figure = r#"<figure><figcaption>F</figcaption><img src="a.png" alt="A"><p>mid</p>
<img src="b.png" alt="B"></figure>"#;
    let expected = [
        "image a.png",
        "caption f",
        "paragraph mid",
        "image b.png",
        "caption b",
    ];
    for wrap in [["", ""], ["<div>", "</div>"], ["<a href='/x'>", "</a>"]] {
        let html = format!(
            "<table><tr><td>{}{figure}{}</td></tr></table>",
            wrap[0], wrap[1]
        );
        assert_eq!(cell_blocks(&html).await, expected, "{html}");
    }
}

#[tokio::test]
async fn every_figcaption_keeps_its_text() {
    let figure = r#"<figure><figcaption>first</figcaption><img src="a.png">
<figcaption>second</figcaption></figure>"#;
    let client = client().await;
    let events = parse_ok(&client, figure, with_document()).await;
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Caption)),
        ["first", "second"]
    );
    let document = document(&events).expect("the fold was requested");
    assert_eq!(picture_captions(document), [["first"]]);
    assert_eq!(
        cell_blocks(&format!("<table><tr><td>{figure}</td></tr></table>")).await,
        ["image a.png", "caption first", "caption second"]
    );
}

#[tokio::test]
async fn a_picture_in_a_figcaption_without_text_is_kept() {
    let linked = r#"<figure><figcaption><a href="/full"><img src="photo.jpg" alt="Photo"></a></figcaption></figure>"#;
    let logo = r#"<figure><img src="m.png"><figcaption><button>Zoom</button><img src="logo.png"></figcaption></figure>"#;
    let client = client().await;
    for (html, expected) in [
        (linked, vec!["photo.jpg"]),
        (logo, vec!["m.png", "logo.png"]),
    ] {
        let events = parse_ok(&client, html, with_document()).await;
        let sources: Vec<&str> = images(&events).iter().map(|i| i.src.as_str()).collect();
        assert_eq!(sources, expected, "{html}");
    }
    let events = parse_ok(&client, linked, with_document()).await;
    assert_eq!(images(&events)[0].hyperlink.as_deref(), Some("/full"));
    let cell = |figure: &str| format!("<table><tr><td>{figure}</td></tr></table>");
    assert_eq!(
        cell_blocks(&cell(linked)).await,
        ["image photo.jpg", "caption photo"]
    );
    assert_eq!(
        cell_blocks(&cell(logo)).await,
        ["image m.png", "image logo.png"]
    );
}

#[tokio::test]
async fn the_caption_of_a_figure_without_a_picture_stays_off_the_pictures_around_it() {
    let table =
        "<figure><figcaption>Table 1</figcaption><table><tr><td>1</td></tr></table></figure>";
    let text = "<figure><figcaption>Listing 1</figcaption></figure>";
    let chart = r#"<figure><img src="chart.png"><figcaption>Figure 1</figcaption></figure>"#;
    let bare = r#"<img src="bare.png">"#;
    let two = r#"<figure><img src="two.png"><figcaption>one</figcaption><figcaption>two</figcaption></figure>"#;
    let client = client().await;
    for (body, expected) in [
        (format!("{table}{chart}"), vec![vec!["Figure 1"]]),
        (
            format!("{bare}{text}{chart}"),
            vec![vec![], vec!["Figure 1"]],
        ),
        (format!("{two}{bare}"), vec![vec!["one"], vec![]]),
    ] {
        for html in [
            body.clone(),
            format!("<table><tr><td>{body}</td></tr></table>"),
        ] {
            let events = parse_ok(&client, &html, with_document()).await;
            let document = document(&events).expect("the fold was requested");
            assert_eq!(integrity_errors(document), Vec::<String>::new());
            assert_eq!(picture_captions(document), expected, "{html}");
        }
    }
}

#[tokio::test]
async fn a_picture_in_a_figcaption_leaves_the_caption_to_the_picture_of_the_figure() {
    let zoom = |src: &str, text: &str| {
        format!(
            r#"<figure><img src="{src}" alt="{src}"><figcaption><img src="zoom.png" alt="Zoom"> {text}</figcaption></figure>"#
        )
    };
    let credit = r#"<figure><img src="a.png"><figcaption>Photo <a href="/cc"><img src="cc.png" alt="CC BY"></a> by Ann</figcaption></figure>"#;
    let blocks = r#"<figure><img src="a.png" alt="ALT"><figcaption><p>Title</p> <ul><li>Credit: X</li></ul></figcaption></figure>"#;
    let inner = r#"<figure><figure><figcaption><img src="logo.png" alt="logo"> Inner</figcaption></figure><img src="main.png" alt="m"><figcaption>Outer</figcaption></figure>"#;
    let last = r#"<img src="last.png" alt="last">"#;
    let client = client().await;
    for (body, expected) in [
        (
            format!("{}{}{last}", zoom("1", "First"), zoom("2", "Second")),
            vec!["First", "Zoom", "Second", "Zoom", "last"],
        ),
        (
            format!("{credit}{last}"),
            vec!["Photo by Ann", "CC BY", "last"],
        ),
        (format!("{blocks}{last}"), vec!["Title Credit: X", "last"]),
        (format!("{inner}{last}"), vec!["logo", "Outer", "last"]),
    ] {
        for html in [
            body.clone(),
            format!("<table><tr><td>{body}</td></tr></table>"),
        ] {
            let events = parse_ok(&client, &html, with_document()).await;
            let document = document(&events).expect("the fold was requested");
            assert_eq!(integrity_errors(document), Vec::<String>::new());
            let expected: Vec<Vec<&str>> = expected.iter().map(|text| vec![*text]).collect();
            assert_eq!(picture_captions(document), expected, "{html}");
        }
    }
    let events = parse_ok(&client, credit, with_document()).await;
    assert_eq!(images(&events)[1].hyperlink.as_deref(), Some("/cc"));
}

#[tokio::test]
async fn the_label_of_a_drawing_is_not_copied_without_end() {
    let label = "l".repeat(30_000);
    let own = r#"<image href="own.png" aria-label="own"/>"#;
    let html = format!(
        r#"<svg width="99" height="99" aria-label="{label}">{}{own}</svg>"#,
        r#"<image href="a.png"/>"#.repeat(1000)
    );
    let client = client().await;
    let events = parse_ok(&client, &html, options(pb::MarkupFormat::Html)).await;
    let images = images(&events);
    assert_eq!(images.len(), 1001);
    assert_eq!(images[0].alt, label);
    assert_eq!(images[1000].alt, "own");
    let copied: usize = images.iter().map(|image| image.alt.len()).sum();
    assert!(copied < 100_000, "{copied} bytes of labels");
}

#[tokio::test]
async fn the_text_inside_a_drawing_or_an_object_is_no_caption() {
    let client = client().await;
    let icon = r#"<svg width="16" height="16"><desc>made by a tool</desc><path d="M0"/></svg>"#;
    let label = r#"<svg aria-hidden="true" viewBox="0 0 9 9"><text>ICON</text></svg>"#;
    let film = r#"<object data="v.swf">Install the plugin</object>"#;
    let drawing = r#"<svg width="99" height="99"><desc>Plot</desc><path d="M0"/></svg>"#;
    for (caption, expected) in [
        (format!("{icon} Caption"), vec![vec!["Caption"]]),
        (icon.to_owned(), vec![vec!["ALT"]]),
        (format!("Fig {label} A"), vec![vec!["Fig A"]]),
        (format!("Film: {film} credits"), vec![vec!["Film: credits"]]),
        (format!("Fig {drawing} B"), vec![vec!["Fig B"], vec![]]),
    ] {
        let figure = format!(
            r#"<figure><img src="a.png" alt="ALT"><figcaption>{caption}</figcaption></figure>"#
        );
        for html in [
            figure.clone(),
            format!("<table><tr><td>{figure}</td></tr></table>"),
        ] {
            let events = parse_ok(&client, &html, with_document()).await;
            let document = document(&events).expect("the fold was requested");
            assert_eq!(picture_captions(document), expected, "{html}");
        }
    }
}

#[tokio::test]
async fn an_element_without_a_mapping_in_a_caption_is_reported() {
    let client = client().await;
    let html = r#"<figure><img src="a.png"><figcaption><p><b>A</b> <font>x</font></p><hr></figcaption></figure>"#;
    let events = parse_ok(&client, html, options(pb::MarkupFormat::Html)).await;
    let mut warned: Vec<&str> = status(&events)
        .warnings
        .iter()
        .map(|warning| warning.message.as_str())
        .collect();
    warned.sort_unstable();
    assert_eq!(warned, ["font", "hr"]);
}

#[tokio::test]
async fn only_a_block_parts_the_words_of_a_caption() {
    let client = client().await;
    for (caption, expected) in [
        (
            "Photo: <span class=author>Ann</span>, 2020",
            "Photo: Ann, 2020",
        ),
        (
            "<span class=cap>F</span>igure 1<span>.</span> Text",
            "Figure 1. Text",
        ),
        (
            "Donau<wbr>dampf (<time>2020</time>) <a name=x>n</a>, <font color=red>red</font>.",
            "Donaudampf (2020) n, red.",
        ),
        (
            "<p>One</p><p>two</p><ul><li>three<li>four</ul>five<hr>six<div>seven</div>eight",
            "One two three four five six seven eight",
        ),
        (
            "<table><tr><td>a<td>b</table><h3>c</h3><blockquote>d</blockquote>",
            "a b c d",
        ),
        (
            "Decorative<svg width=9 height=9><path d=M0 /></svg>ly<object data=v.swf>x</object>.",
            "Decoratively.",
        ),
    ] {
        let figure = format!("<figure><img src=a.png><figcaption>{caption}</figcaption></figure>");
        for html in [
            figure.clone(),
            format!("<table><tr><td>{figure}</td></tr></table>"),
        ] {
            let events = parse_ok(&client, &html, with_document()).await;
            let document = document(&events).expect("the fold was requested");
            assert_eq!(picture_captions(document), [[expected]], "{html}");
        }
    }
}

#[tokio::test]
async fn a_picture_a_dropped_object_falls_back_to_is_no_picture() {
    let client = client().await;
    let film = r#"<object data="v.swf">old <img src="f.png" alt="F"><svg width="99" height="99"><path d="M0"/></svg></object>"#;
    for body in [
        format!("<figure><img src=a.png><figcaption>A {film} B</figcaption></figure>"),
        format!("<p>A <img src=a.png> {film} B</p>"),
        format!("<h2>A <img src=a.png> {film} B</h2>"),
    ] {
        for html in [
            body.clone(),
            format!("<table><tr><td>{body}</td></tr></table>"),
        ] {
            let events = parse_ok(&client, &html, with_document()).await;
            let document = document(&events).expect("the fold was requested");
            let sources: Vec<&str> = document
                .pictures
                .iter()
                .filter_map(|picture| picture.image.as_ref())
                .map(|image| image.uri.as_str())
                .collect();
            assert_eq!(sources, ["a.png"], "{html}");
        }
    }
}

#[tokio::test]
async fn a_picture_parts_the_words_on_its_two_sides() {
    let client = client().await;
    for picture in [
        "<img src=b.png>",
        r#"<svg viewBox="0 0 24 24"><path d="M0 0h9"/></svg>"#,
        "<object data=c.png type=image/png></object>",
        "<embed src=c.png>",
        "<picture>\n<source srcset=q.webp>\n<img src=b.png>\n</picture>",
        // Never closed, it holds the rest of the caption.
        "<picture>\n<img src=b.png>",
    ] {
        for (before, after, expected) in [
            ("<span>Photo</span>", "<span>Ann</span>", "Photo Ann"),
            ("Photo:", "Ann", "Photo: Ann"),
            ("Photo: Ann", ", 2020", "Photo: Ann, 2020"),
            ("Ann (", "<b>flag</b>", "Ann (flag"),
            ("(Ann", ")", "(Ann)"),
            ("Photo", " Ann", "Photo Ann"),
            ("Figure 1", "(detail)", "Figure 1 (detail)"),
            ("Skyline", "<b>© Ann</b>", "Skyline © Ann"),
            ("Skyline", "– Ann", "Skyline – Ann"),
            ("He said", "“yes”", "He said “yes”"),
            (
                "Der Film „Metropolis“",
                "von Lang",
                "Der Film „Metropolis“ von Lang",
            ),
            ("Der Film", "»Metropolis«", "Der Film »Metropolis«"),
            ("Hon säger", "”ja”", "Hon säger ”ja”"),
            ("By", " <b>Ann</b> <i>Lee</i>, 2020", "By Ann Lee, 2020"),
            ("「", "東京", "「東京"),
            ("", "Ann", "Ann"),
        ] {
            let figure = format!(
                "<figure><img src=a.png><figcaption>{before}{picture}{after}</figcaption></figure>"
            );
            for html in [
                figure.clone(),
                format!("<table><tr><td>{figure}</td></tr></table>"),
            ] {
                let events = parse_ok(&client, &html, with_document()).await;
                let document = document(&events).expect("the fold was requested");
                assert_eq!(picture_captions(document)[0], [expected], "{html}");
                assert_eq!(document.pictures.len(), 2, "{html}");
            }
        }
    }
}
