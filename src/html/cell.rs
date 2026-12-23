// SPDX-License-Identifier: Apache-2.0

//! The content of one table cell of the HTML fold: its flat text, and its
//! structure as cell blocks when it is rich.

use scraper::ElementRef;
use scraper::node::Node;

use super::table::cell_table;
use super::{
    CONTAINERS, SKIPPED, anchor_of, child_element, image_block, inline_mark, language_class,
    link_mark,
};
use crate::parse::Image;
use crate::proto::v1 as pb;
use crate::spans::{Inline, Mark};

/// One table cell's text and the runs inside it.
///
/// Deliberately not [`Walk::flatten`]: a cell is flattened without emitting
/// anything, because a block event between a `TableRow` and its `TableEnd`
/// would break the stream's document order.
pub(super) fn cell_inline(cell: &ElementRef<'_>) -> (String, Vec<pb::InlineSpan>) {
    let mut inline = Inline::default();
    cell_children(cell, &mut inline);
    let (text, spans) = inline.take();
    (text, spans)
}

/// Walk one cell subtree into a flattener, recording the runs its inline
/// elements declare and flattening everything else.
fn cell_children(element: &ElementRef<'_>, inline: &mut Inline) {
    for node in element.children() {
        match node.value() {
            Node::Text(text) => inline.push(text),
            Node::Element(_) => {
                let child = ElementRef::wrap(node).expect("an element node wraps");
                let name = child.value().name().to_ascii_lowercase();
                if SKIPPED.contains(&name.as_str()) {
                    continue;
                }
                if name == "br" {
                    inline.push_verbatim("\n");
                    continue;
                }
                let link = (name == "a").then(|| link_mark(&child)).flatten();
                let mark = link.clone().or_else(|| inline_mark(&child, &name));
                match (link.is_some(), mark) {
                    (true, Some(mark)) => inline.open_link_mark(mark),
                    (false, Some(mark)) => inline.open(mark),
                    (_, None) => {
                        // A block inside a cell is a word boundary, not a
                        // run: its text joins the cell's.
                        inline.space();
                        cell_children(&child, inline);
                        inline.space();
                        continue;
                    }
                }
                cell_children(&child, inline);
                if link.is_some() {
                    inline.close_link();
                } else {
                    inline.close();
                }
            }
            _ => {}
        }
    }
}

/// Whether a cell is rich: it holds nested block structure (a table, a
/// list, a heading, a `pre` with inline structure inside it) or the
/// inline formatting a flat projection cannot say (`u`, `ins`, `sub`,
/// `sup`). This is docling's rule for when a cell's content becomes a
/// group of blocks rather than flat text alone.
pub(super) fn is_rich_cell(cell: &ElementRef<'_>) -> bool {
    let mut stack: Vec<ElementRef<'_>> = cell.child_elements().collect();
    while let Some(element) = stack.pop() {
        let name = element.value().name();
        match name {
            "table" | "ul" | "ol" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "u" | "ins"
            | "sub" | "sup" => return true,
            // A `pre` is a code block, which flat text carries; one holding
            // inline elements has structure the flat text cannot say.
            "pre" if element.child_elements().next().is_some() => return true,
            _ => stack.extend(element.child_elements()),
        }
    }
    false
}

/// A rich cell's content as cell blocks: the nested tables, lists,
/// headings and structured code the flat text flattens away, with the
/// prose between them as paragraphs.
///
/// This is a second, structured walk beside the flat one, and it emits
/// nothing: no block events may stream between a `TableRow` and its
/// `TableEnd`, so the blocks ride on the cell itself.
pub(super) fn cell_blocks(
    cell: &ElementRef<'_>,
    source: &pb::CollectorSource,
) -> Vec<pb::CellBlock> {
    let mut walk = CellBlocks::default();
    walk.children(cell, source);
    walk.flush(source);
    walk.blocks
}

/// The accumulating state of the structured cell walk: the blocks built
/// so far and the prose collected since the last block boundary.
#[derive(Default)]
struct CellBlocks {
    blocks: Vec<pb::CellBlock>,
    inline: Inline,
}

impl CellBlocks {
    /// One level of a rich cell's content: block elements become blocks,
    /// everything between them collects as prose.
    fn children(&mut self, element: &ElementRef<'_>, source: &pb::CollectorSource) {
        for node in element.children() {
            match node.value() {
                Node::Text(text) => self.inline.push(text),
                Node::Element(_) => {
                    let child = ElementRef::wrap(node).expect("an element node wraps");
                    let name = child.value().name().to_ascii_lowercase();
                    match name.as_str() {
                        _ if SKIPPED.contains(&name.as_str()) => {}
                        "table" => {
                            self.flush(source);
                            self.blocks.push(pb::CellBlock {
                                kind: Some(pb::cell_block::Kind::Table(cell_table(&child, source))),
                            });
                        }
                        "ul" => {
                            self.flush(source);
                            self.list(&child, false, 1, source);
                        }
                        "ol" => {
                            self.flush(source);
                            self.list(&child, true, 1, source);
                        }
                        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                            self.flush(source);
                            let mut inline = Inline::default();
                            cell_runs(&child, &mut inline, false);
                            let (text, spans) = inline.take();
                            if !text.is_empty() {
                                let level = u32::from(name.as_bytes()[1] - b'0');
                                let mut block = cell_text_block(
                                    pb::BlockLabel::SectionHeader,
                                    text,
                                    spans,
                                    source,
                                );
                                block.level = Some(level);
                                block.anchor_id = anchor_of(&child);
                                self.blocks.push(into_cell_text(block));
                            }
                        }
                        "pre" if child.child_elements().next().is_some() => {
                            self.flush(source);
                            self.pre(&child, source);
                        }
                        "img" => {
                            self.flush(source);
                            if let Some(image) = image_block(&child) {
                                self.blocks.push(cell_image_block(image, source));
                            }
                        }
                        // A container is a boundary, not a block of its
                        // own: its content joins the cell's sequence.
                        _ if CONTAINERS.contains(&name.as_str()) => {
                            self.flush(source);
                            self.children(&child, source);
                        }
                        _ => cell_run_element(&child, &mut self.inline, false),
                    }
                }
                _ => {}
            }
        }
    }

    /// The prose accumulated since the last block, as one paragraph block.
    fn flush(&mut self, source: &pb::CollectorSource) {
        if self.inline.is_empty() {
            return;
        }
        let (text, spans) = self.inline.take();
        if text.is_empty() {
            return;
        }
        self.blocks.push(into_cell_text(cell_text_block(
            pb::BlockLabel::Paragraph,
            text,
            spans,
            source,
        )));
    }

    /// A list inside a rich cell: one list-item block per `li`, a nested
    /// list following the item it belongs to.
    fn list(
        &mut self,
        list: &ElementRef<'_>,
        ordered: bool,
        depth: u32,
        source: &pb::CollectorSource,
    ) {
        // As on the document level: a marker exists only when the source
        // numbered the list itself.
        let start: Option<u64> = list
            .attr("start")
            .and_then(|start| start.trim().parse().ok())
            .filter(|_| ordered);
        let mut counter = start;
        for child in list.child_elements() {
            match child.value().name() {
                "li" => {
                    let marker = counter.map(|n| format!("{n}."));
                    if let Some(n) = counter.as_mut() {
                        *n += 1;
                    }
                    self.list_item(&child, ordered, depth, marker, source);
                }
                "ul" => self.list(&child, false, depth + 1, source),
                "ol" => self.list(&child, true, depth + 1, source),
                // A wrapper around items is transparent.
                "div" => self.list(&child, ordered, depth, source),
                // Anything else keeps its text, as a paragraph between
                // the items around it.
                _ => {
                    let mut inline = Inline::default();
                    cell_run_element(&child, &mut inline, false);
                    let (text, spans) = inline.take();
                    if !text.is_empty() {
                        self.blocks.push(into_cell_text(cell_text_block(
                            pb::BlockLabel::Paragraph,
                            text,
                            spans,
                            source,
                        )));
                    }
                }
            }
        }
    }

    /// One `li`: its inline content is the item's text, nested lists
    /// follow as deeper items.
    fn list_item(
        &mut self,
        li: &ElementRef<'_>,
        ordered: bool,
        depth: u32,
        marker: Option<String>,
        source: &pb::CollectorSource,
    ) {
        let mut inline = Inline::default();
        let mut nested = Vec::new();
        for node in li.children() {
            match node.value() {
                Node::Text(text) => inline.push(text),
                Node::Element(_) => {
                    let child = ElementRef::wrap(node).expect("an element node wraps");
                    match child.value().name() {
                        "ul" | "ol" => nested.push(child),
                        _ => cell_run_element(&child, &mut inline, false),
                    }
                }
                _ => {}
            }
        }
        let (text, spans) = inline.take();
        if !text.is_empty() {
            let mut block = cell_text_block(pb::BlockLabel::ListItem, text, spans, source);
            block.enumerated = ordered;
            block.marker = marker;
            block.list_depth = Some(depth);
            block.anchor_id = anchor_of(li);
            self.blocks.push(into_cell_text(block));
        }
        for child in nested {
            match child.value().name() {
                "ul" => self.list(&child, false, depth + 1, source),
                "ol" => self.list(&child, true, depth + 1, source),
                _ => {}
            }
        }
    }

    /// A `pre` with inline structure: the text verbatim as a code block,
    /// every run code-styled, and the inner elements' own runs kept — the
    /// link inside stays a link rather than the whole becoming a bare
    /// backticked fragment.
    fn pre(&mut self, pre: &ElementRef<'_>, source: &pb::CollectorSource) {
        let mut inline = Inline::default();
        inline.open(Mark::style(pb::SpanStyle::Code));
        cell_runs(pre, &mut inline, true);
        inline.close();
        let (text, spans) = inline.take();
        if text.trim().is_empty() {
            return;
        }
        let mut block = cell_text_block(pb::BlockLabel::Code, text, spans, source);
        block.language = language_class(pre)
            .or_else(|| child_element(pre, "code").and_then(|code| language_class(&code)));
        block.anchor_id = anchor_of(pre);
        self.blocks.push(into_cell_text(block));
    }
}

/// One text block of a rich cell, stamped with the parse's provenance.
/// Its `index` is unused: the cell carrying it is its position.
fn cell_text_block(
    label: pb::BlockLabel,
    text: String,
    spans: Vec<pb::InlineSpan>,
    source: &pb::CollectorSource,
) -> pb::TextBlock {
    pb::TextBlock {
        label: label as i32,
        text,
        source: Some(source.clone()),
        spans,
        ..pb::TextBlock::default()
    }
}

/// Wrap a rich cell's text block as a cell block.
fn into_cell_text(block: pb::TextBlock) -> pb::CellBlock {
    pb::CellBlock {
        kind: Some(pb::cell_block::Kind::Text(block)),
    }
}

/// One image of a rich cell, as the wire's own image block.
fn cell_image_block(image: Image, source: &pb::CollectorSource) -> pb::CellBlock {
    pb::CellBlock {
        kind: Some(pb::cell_block::Kind::Image(pb::ImageBlock {
            index: 0,
            src: image.src,
            alt: image.alt,
            title: image.title,
            source_line: image.source_line,
            source: Some(source.clone()),
            anchor_id: image.anchor_id,
            width: image.width,
            height: image.height,
            hyperlink: image.hyperlink,
        })),
    }
}

/// Walk an inline subtree into a cell block's flattener: the same marks
/// the flat walk records, with `verbatim` keeping the author's spacing
/// inside `pre`.
fn cell_runs(element: &ElementRef<'_>, inline: &mut Inline, verbatim: bool) {
    for node in element.children() {
        match node.value() {
            Node::Text(text) => {
                if verbatim {
                    inline.push_verbatim(text);
                } else {
                    inline.push(text);
                }
            }
            Node::Element(_) => {
                let child = ElementRef::wrap(node).expect("an element node wraps");
                cell_run_element(&child, inline, verbatim);
            }
            _ => {}
        }
    }
}

/// One element's contribution to a cell block's runs: its own mark over
/// the run it covers, or its text flattened in with word boundaries.
fn cell_run_element(element: &ElementRef<'_>, inline: &mut Inline, verbatim: bool) {
    let name = element.value().name().to_ascii_lowercase();
    if SKIPPED.contains(&name.as_str()) {
        return;
    }
    if name == "br" {
        inline.push_verbatim("\n");
        return;
    }
    let link = (name == "a").then(|| link_mark(element)).flatten();
    let mark = link.clone().or_else(|| inline_mark(element, &name));
    match (link.is_some(), mark) {
        (true, Some(mark)) => inline.open_link_mark(mark),
        (false, Some(mark)) => inline.open(mark),
        (_, None) => {
            inline.space();
            cell_runs(element, inline, verbatim);
            inline.space();
            return;
        }
    }
    cell_runs(element, inline, verbatim);
    if link.is_some() {
        inline.close_link();
    } else {
        inline.close();
    }
}
