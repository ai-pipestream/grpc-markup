// SPDX-License-Identifier: Apache-2.0

//! What the LaTeX test files share: one body in, and the views on its
//! events they compare.

use super::{blocks_labelled, client, document, options, parse_ok, table_rows, texts};
use grpc_markup::document::v1 as doc;
use grpc_markup::document_fold::integrity_errors;
use grpc_markup::proto::v1 as pb;

/// The events of one LaTeX body, the folded Document among them.
pub async fn body(latex: &str) -> Vec<pb::ParseMarkupResponse> {
    let client = client().await;
    let source =
        format!("\\documentclass{{article}}\n\\begin{{document}}\n{latex}\n\\end{{document}}\n");
    let options = pb::ParseOptions {
        emit_document: true,
        ..options(pb::MarkupFormat::Latex)
    };
    let events = parse_ok(&client, &source, options).await;
    let folded = document(&events).expect("the fold was requested");
    assert_eq!(integrity_errors(folded), Vec::<String>::new());
    events
}

pub fn paragraphs(events: &[pb::ParseMarkupResponse]) -> Vec<String> {
    texts(&blocks_labelled(events, pb::BlockLabel::Paragraph))
}

/// Each row as `(column, column span, row span, text)` cells.
pub fn cells(events: &[pb::ParseMarkupResponse]) -> Vec<Vec<(u32, u32, u32, String)>> {
    table_rows(events)
        .iter()
        .map(|row| {
            row.cells
                .iter()
                .map(|cell| {
                    (
                        cell.column_index,
                        cell.column_span,
                        cell.row_span,
                        cell.text.clone(),
                    )
                })
                .collect()
        })
        .collect()
}

pub fn rows(events: &[pb::ParseMarkupResponse]) -> Vec<Vec<String>> {
    cells(events)
        .into_iter()
        .map(|row| row.into_iter().map(|(.., text)| text).collect())
        .collect()
}

pub fn text_at<'d>(folded: &'d doc::Document, reference: &str) -> &'d str {
    let index: usize = reference
        .strip_prefix("#/texts/")
        .and_then(|index| index.parse().ok())
        .expect("a text ref");
    match folded.texts[index].item.as_ref() {
        Some(doc::base_text_item::Item::Text(text)) => &text.base.as_ref().unwrap().text,
        other => panic!("not a text item: {other:?}"),
    }
}

/// The captions of each picture, then of each table.
pub fn captions(events: &[pb::ParseMarkupResponse]) -> (Vec<Vec<String>>, Vec<Vec<String>>) {
    let folded = document(events).expect("the fold was requested");
    let resolve = |refs: &[doc::RefItem]| {
        refs.iter()
            .map(|caption| text_at(folded, &caption.r#ref).to_owned())
            .collect::<Vec<_>>()
    };
    (
        folded
            .pictures
            .iter()
            .map(|picture| resolve(&picture.captions))
            .collect(),
        folded
            .tables
            .iter()
            .map(|table| resolve(&table.captions))
            .collect(),
    )
}
