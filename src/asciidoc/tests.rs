// SPDX-License-Identifier: Apache-2.0

use super::*;

#[test]
fn attribute_entries_parse_and_prose_colons_do_not() {
    assert_eq!(
        attribute_entry(":author: Ada Lovelace"),
        Some(("author".to_owned(), "Ada Lovelace".to_owned()))
    );
    assert_eq!(
        attribute_entry(":toc:"),
        Some(("toc".to_owned(), String::new()))
    );
    assert_eq!(attribute_entry("not: an attribute"), None);
    assert_eq!(attribute_entry(": bad :"), None);
}

#[test]
fn list_markers_carry_kind_and_marker_depth() {
    assert_eq!(
        list_item("* top"),
        Some(("*".to_owned(), false, 1, "top".to_owned()))
    );
    assert_eq!(
        list_item("** nested"),
        Some(("**".to_owned(), false, 2, "nested".to_owned()))
    );
    assert_eq!(
        list_item(". first"),
        Some((".".to_owned(), true, 1, "first".to_owned()))
    );
    assert_eq!(
        list_item("... deep"),
        Some(("...".to_owned(), true, 3, "deep".to_owned()))
    );
    assert_eq!(
        list_item("3. third"),
        Some(("3.".to_owned(), true, 1, "third".to_owned()))
    );
    assert_eq!(
        list_item("- dash"),
        Some(("-".to_owned(), false, 1, "dash".to_owned()))
    );
    assert_eq!(list_item(".Caption line"), None, "no space, no item");
    assert_eq!(list_item("*bold* text"), None);
    assert_eq!(list_item("plain text"), None);
}

#[test]
fn headings_use_doclings_level_rule() {
    assert_eq!(heading("= Title"), Some((1, "Title".to_owned())));
    assert_eq!(heading("=== Deep"), Some((3, "Deep".to_owned())));
    assert_eq!(heading("=no space"), None);
    assert_eq!(heading("prose = prose"), None);
}

#[test]
fn image_macros_split_path_and_alt_from_geometry() {
    assert_eq!(
        image_macro("image::figs/a.png[The engine, width=200, height=100]"),
        Some(("figs/a.png".to_owned(), "The engine".to_owned()))
    );
    assert_eq!(
        image_macro("image::b.png[]"),
        Some(("b.png".to_owned(), String::new()))
    );
    assert_eq!(image_macro("image:inline.png[x]"), None, "block form only");
}

#[test]
fn cell_specs_are_parsed_where_they_used_to_be_deleted() {
    let (text, spec) = split_cell_spec("value 2+");
    assert_eq!(text, "value");
    let spec = spec.expect("a span factor");
    assert_eq!(spec.column_span, 2, "the factor lands on the cell");
    assert_eq!(spec.row_span, 1);

    let (text, spec) = split_cell_spec("value 2.3+^.^h");
    assert_eq!(text, "value");
    let spec = spec.expect("spans, alignment and a style letter");
    assert_eq!((spec.column_span, spec.row_span), (2, 3));
    assert_eq!(spec.align, pb::Alignment::Center);
    assert_eq!(spec.valign, pb::Alignment::Middle);
    assert!(spec.is_header());

    let (text, spec) = split_cell_spec("3*");
    assert_eq!(text, "");
    assert_eq!(spec.expect("a duplication factor").repeat, 3);
}

#[test]
fn prose_is_not_mistaken_for_a_specifier() {
    for prose in ["Eth", "plain", "value 12", "value >x"] {
        let (text, spec) = split_cell_spec(prose);
        assert_eq!(text, prose, "{prose}");
        assert!(spec.is_none(), "{prose}");
    }
}

#[test]
fn a_multi_byte_whitespace_before_the_last_word_is_a_boundary_not_a_crash() {
    for text in ["Nom\u{a0}complet", "fin\u{2003}", "\u{3000}mot"] {
        let (prose, spec) = split_cell_spec(text);
        assert!(spec.is_none(), "{text:?}: {spec:?}");
        assert_eq!(prose, text.trim_end());
    }
    for text in ["Nom\u{a0}complet\u{a0}2+", "Nom\u{a0}complet\u{3000}2+"] {
        let (prose, spec) = split_cell_spec(text);
        assert_eq!(prose, "Nom\u{a0}complet");
        assert_eq!(spec.expect("a span factor after the space").column_span, 2);
    }
}

#[test]
fn a_row_may_open_with_a_specifier_instead_of_a_pipe() {
    let (lead, row) = table_row("2+^|Spanning").expect("a row");
    let lead = lead.expect("a leading specifier");
    assert_eq!(lead.column_span, 2);
    assert_eq!(lead.align, pb::Alignment::Center);
    assert_eq!(row, "Spanning");

    let (lead, row) = table_row("|Name |Role").expect("a row");
    assert!(lead.is_none());
    assert_eq!(row, "Name |Role");

    assert!(table_row("layout between rows").is_none());
}

#[test]
fn an_anchor_line_is_recognized_and_prose_brackets_are_not() {
    assert_eq!(anchor_line("[[intro]]").as_deref(), Some("intro"));
    assert_eq!(
        anchor_line("[[intro,Introduction générale]]").as_deref(),
        Some("intro"),
        "the reference text is not the name"
    );
    assert_eq!(anchor_line("  [[intro]]  ").as_deref(), Some("intro"));
    assert_eq!(anchor_line("[[ ]]"), None);
    assert_eq!(anchor_line("[[a b]]"), None);
    assert_eq!(anchor_line("voir [[intro]] plus bas"), None);
}

#[test]
fn inline_anchors_come_out_of_the_text_at_the_position_they_stood() {
    let (text, spans) = take_anchors("Le café [[goût]] est prêt [[fin]]");
    assert_eq!(text, "Le café  est prêt ");
    assert_eq!(spans.len(), 2);
    let first = spans[0].range.expect("a range");
    assert_eq!(
        (first.start, first.end),
        (8, 8),
        "an anchor names a position, and the offsets count code points"
    );
    assert_eq!(spans[0].anchor_id.as_deref(), Some("goût"));
    let second = spans[1].range.expect("a range");
    assert_eq!((second.start, second.end), (18, 18));
    assert_eq!(spans[1].anchor_id.as_deref(), Some("fin"));
}

#[test]
fn brackets_that_are_not_an_anchor_stay_in_the_text() {
    let (text, spans) = take_anchors("un tableau [[1]] et [[a b]] et [[ouvert");
    assert_eq!(text, "un tableau  et [[a b]] et [[ouvert");
    assert_eq!(spans.len(), 1, "only the well-formed id is an anchor");
    assert_eq!(spans[0].anchor_id.as_deref(), Some("1"));
}

#[test]
fn source_attributes_declare_the_language() {
    assert_eq!(
        source_attribute("[source,rust]"),
        Some(Some("rust".to_owned()))
    );
    assert_eq!(
        source_attribute("[source, python ]"),
        Some(Some("python".to_owned()))
    );
    assert_eq!(source_attribute("[source]"), Some(None));
    assert_eq!(source_attribute("[quote]"), None);
}

#[test]
fn fence_and_setext_title_helpers_match_docling_rules() {
    assert_eq!(fence_delimiter("----"), Some(("----".to_owned(), false)));
    assert_eq!(
        fence_delimiter("------  "),
        Some(("------".to_owned(), false))
    );
    assert_eq!(fence_delimiter("...."), Some(("....".to_owned(), true)));
    assert_eq!(fence_delimiter("---"), None);
    assert_eq!(fence_delimiter("..."), None);

    assert_eq!(
        setext_title(&["Title", "-----"], 0).as_deref(),
        Some("Title")
    );
    assert_eq!(
        setext_title(&["Title", "----"], 0).as_deref(),
        Some("Title")
    );
    assert_eq!(
        setext_title(&["Title", "------"], 0).as_deref(),
        Some("Title")
    );
    assert_eq!(setext_title(&["Title", "---"], 0), None);
    assert_eq!(setext_title(&[".Caption", "--------"], 0), None);
    assert_eq!(setext_title(&["// comment", "----------"], 0), None);
    assert_eq!(setext_title(&["[source]", "--------"], 0), None);
    assert_eq!(setext_title(&["-----", "-----"], 0), None);

    assert!(is_comment_fence("////"));
    assert!(is_content_delimiter("--"));
    assert!(is_content_delimiter("===="));
    assert!(is_content_delimiter("****"));
    assert!(is_content_delimiter("____"));
    assert!(is_content_delimiter("++++"));
}
